//! Configuration model, loading, and validation.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result, io_error};
use crate::toolchain::{ProfileSetting, ToolProfile};

/// Maximum encoded size of a configuration file.
pub const MAX_CONFIG_BYTES: u64 = 128 * 1024;
/// The only accepted configuration schema version.
pub const SCHEMA_VERSION: u32 = 1;

pub(crate) fn resolve_working_directory(path: &Path) -> Result<PathBuf> {
    let resolved = path.canonicalize().map_err(|source| {
        io_error(
            "resolve working directory",
            Some(&path.to_string_lossy()),
            source,
        )
    })?;
    if !resolved.is_dir() {
        return Err(Error::InvalidPath {
            path: resolved.display().to_string(),
            reason: "not a directory".into(),
        });
    }
    Ok(resolved)
}

/// The canonical Sav local-provider identifier, not a frontend-specific enum.
pub use sav::LocalModelProvider as ModelProvider;

/// One selectable model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Model {
    /// The user-facing selector shown and accepted in the UI.
    pub id: String,
    /// The provider the model talks to.
    pub provider: ModelProvider,
    /// The provider base URL. Defaults to the provider's standard endpoint.
    #[serde(default)]
    pub base_url: String,
    /// The provider-facing model selector.
    pub model: String,
    /// Marks this entry as the default model for its provider. Used only as a
    /// fall-back when the (default) provider reports no active model; at most
    /// one entry per provider may be marked default.
    #[serde(default)]
    pub is_default: bool,
    /// Fallback context hint when serving capacity cannot be discovered.
    #[serde(default)]
    pub context_limit: Option<usize>,
    /// Explicit generation reserve; absence chooses a window-aware default.
    #[serde(default)]
    pub response_reserve: Option<u32>,
    /// The per-turn deadline in seconds.
    #[serde(default = "default_deadline")]
    pub deadline_secs: u64,
    /// Total attempts (the initial try plus retries) for one turn before giving
    /// up on a transient, recoverable failure.
    #[serde(default = "default_max_attempts")]
    pub max_attempts: u32,
    /// Base backoff delay, in seconds, before the first retry.
    #[serde(default = "default_retry_base_delay_secs")]
    pub retry_base_delay_secs: u64,
    /// Upper bound, in seconds, on any single retry backoff delay.
    #[serde(default = "default_retry_max_delay_secs")]
    pub retry_max_delay_secs: u64,
    /// Inter-token cadence watchdog timeout, in seconds. If the provider sends
    /// no token for longer than this gap after the first token, the turn is
    /// treated as stalled and retried, so a generous per-turn deadline can never
    /// turn a hung provider into a silent multi-minute hang. `0` disables the
    /// watchdog. Defaults to 30s, comfortably above the ~1s gap of a healthy
    /// stream but well below a genuine stall.
    #[serde(default = "default_cadence_timeout_secs")]
    pub cadence_timeout_secs: u64,
}

/// Resolved selected-model budgets and their operational provenance.
#[derive(Debug, Clone, Copy)]
pub struct ModelBudgets {
    pub context_limit: usize,
    pub context_source: &'static str,
    pub response_source: &'static str,
    pub limits: crate::session::RunLimits,
    context_hint: Option<(usize, &'static str)>,
    probe_after_load: bool,
}

impl ModelBudgets {
    /// Builds a context window with the same discovery policy for fresh contexts.
    pub fn context(self) -> crate::context::ContextManager {
        let mut context = crate::context::ContextManager::for_model(self.context_limit);
        context.set_serving_policy(
            self.context_hint,
            self.context_source,
            self.response_source == "automatic",
            self.probe_after_load,
        );
        context
    }
}

impl Model {
    /// Resolves CLI/configured budgets or bounded selected-model discovery.
    pub fn resolve_budgets(
        &self,
        context_override: Option<usize>,
        response_override: Option<u32>,
        limits: crate::session::RunLimits,
    ) -> Result<ModelBudgets> {
        self.resolve_budgets_cancellable(
            context_override,
            response_override,
            limits,
            &sav::CancellationToken::new(),
        )
    }

    pub(crate) fn resolve_budgets_cancellable(
        &self,
        context_override: Option<usize>,
        response_override: Option<u32>,
        mut limits: crate::session::RunLimits,
        cancellation: &sav::CancellationToken,
    ) -> Result<ModelBudgets> {
        let context_hint = context_override
            .map(|limit| (limit, "CLI"))
            .or_else(|| self.context_limit.map(|limit| (limit, "configuration")));
        let transport = self.transport()?;
        // Without a hint a provider that is loading has more time to respond.
        let deadline = if context_hint.is_some() {
            std::time::Duration::from_secs(2)
        } else {
            sav::ModelTransport::deadline(&transport)
        };
        let (capacity, probe_after_load) = match sav::ModelTransport::serving_context(
            &transport,
            &self.model,
            cancellation,
            deadline,
        ) {
            Ok(capacity) => (capacity, capacity.is_none()),
            Err(sav::Error::ModelTransportCancelled) => return Err(Error::Cancelled),
            Err(error) if error.is_optional_capacity_unavailable() => {
                tracing::warn!(model = %self.id, %error, "serving capacity unavailable");
                (None, true)
            }
            Err(error) => {
                return Err(Error::Config {
                    path: None,
                    reason: format!(
                        "could not discover serving capacity for `{}`: {error}",
                        self.id
                    ),
                });
            }
        };
        let (context_limit, context_source) = capacity.map(|limit| (limit, "provider"))
            .or(context_hint)
            .ok_or_else(|| Error::Config {
                path: None,
                reason: format!("serving capacity for `{}` is unavailable; set models.context_limit or --context-limit as a fallback hint", self.id),
            })?;
        if !(2..=1_048_576).contains(&context_limit) {
            return Err(Error::Config {
                path: None,
                reason: "context_limit must be in 2..=1048576 tokens".into(),
            });
        }
        let (reserve, response_source) = if let Some(reserve) = response_override {
            (reserve, "CLI")
        } else if let Some(reserve) = self.response_reserve {
            (reserve, "configuration")
        } else {
            ((context_limit / 4).clamp(1, 8192) as u32, "automatic")
        };
        limits.response_reserve = reserve;
        limits.validate()?;
        if context_limit <= reserve as usize {
            return Err(Error::Config {
                path: None,
                reason: "context_limit must exceed response_reserve".into(),
            });
        }
        Ok(ModelBudgets {
            context_limit,
            context_source,
            response_source,
            limits,
            context_hint,
            probe_after_load,
        })
    }

    /// Builds the sole direct transport with this model's bounded watchdogs.
    ///
    /// The provider may have to load (or switch to) this model and prefill the
    /// complete prompt before it accepts a request or streams its first token,
    /// and that switch legitimately takes much longer than an ordinary request.
    /// The slot-allocation phase (waiting for the provider to accept) and the
    /// time-to-first-token watchdog are therefore each granted the turn's own
    /// `deadline_secs` budget: a slow model switch is waited for to completion
    /// instead of being retried into failure. A genuinely hung provider is
    /// still bounded by the per-attempt deadline, and a stall after the first
    /// token is still caught by the inter-token cadence watchdog.
    pub fn transport(&self) -> Result<sav::DirectModelTransport> {
        self.native()
            .transport()
            .map_err(|error| Error::ModelTransport {
                model: Some(self.id.clone()),
                reason: error.to_string(),
            })
    }

    /// Shared model/options representation, also used to parse explicit entries.
    pub fn native(&self) -> sav::registry::NativeModel {
        sav::registry::NativeModel {
            provider: self.provider,
            base_url: self.base_url.clone(),
            model: self.model.clone(),
            context_limit: self.context_limit,
            response_reserve: self.response_reserve,
            deadline_secs: self.deadline_secs,
            max_attempts: self.max_attempts,
            retry_base_delay_secs: self.retry_base_delay_secs,
            retry_max_delay_secs: self.retry_max_delay_secs,
            cadence_timeout_secs: self.cadence_timeout_secs,
        }
    }

    /// Retry limits shared by both terminal and headless session construction.
    pub fn retry_policy(&self) -> crate::retry::RetryPolicy {
        crate::retry::RetryPolicy::new(
            self.max_attempts,
            std::time::Duration::from_secs(self.retry_base_delay_secs),
            std::time::Duration::from_secs(self.retry_max_delay_secs),
        )
    }
}

fn default_deadline() -> u64 {
    // A single long-context turn (large prefill plus thousands of generated
    // tokens) can take over a couple of minutes, so the default per-turn budget
    // comfortably covers one attempt. A stalled provider is still caught quickly
    // by the slot/TTFT/cadence watchdogs, and retries add further headroom.
    300
}

fn default_max_attempts() -> u32 {
    crate::retry::DEFAULT_MAX_ATTEMPTS
}

fn default_retry_base_delay_secs() -> u64 {
    2
}

fn default_retry_max_delay_secs() -> u64 {
    30
}

fn default_cadence_timeout_secs() -> u64 {
    30
}

/// Paths to the independent sandbox enforcement boundary.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxPaths {
    /// Path to the `galla` executable.
    pub runner: PathBuf,
    /// Path to the Bubblewrap backend executable.
    pub backend: PathBuf,
    /// The configured per-call execution resource limits.
    pub limits: SandboxLimits,
}

impl Default for SandboxPaths {
    fn default() -> Self {
        SandboxPaths {
            runner: SandboxPaths::default_runner(),
            backend: SandboxPaths::default_backend(),
            limits: SandboxLimits::default(),
        }
    }
}

impl SandboxPaths {
    /// The default sandbox runner path when not configured.
    ///
    /// No hardcoded system installation path is consulted: a system-wide
    /// `/usr/local/bin/galla` is not an approved location and must not be
    /// silently selected. Resolution order is the explicit environment
    /// override (`KVIST_GALLA`), then the user-specific Kvist installation
    /// location (`$HOME/.kvist/bin/galla`), then the current build's sibling,
    /// then the local build directories. When none exists the returned path
    /// does not exist, so the caller fails closed with an actionable error
    /// instead of executing against an uninstalled runner.
    pub fn default_runner() -> PathBuf {
        // Explicit operator-selected runner override.
        if let Some(path) = std::env::var_os("KVIST_GALLA") {
            let path = PathBuf::from(path);
            if path.is_file() {
                return path;
            }
        }
        // User-specific Kvist installation location
        if let Some(home) = std::env::var_os("HOME") {
            let user_runner = PathBuf::from(home).join(".kvist/bin/galla");
            if user_runner.is_file() {
                return user_runner;
            }
        }
        // The current build's sibling installation (same target directory).
        if let Some(path) = std::env::current_exe().ok().and_then(|executable| {
            executable
                .parent()
                .and_then(Path::parent)
                .map(|directory| directory.join("galla"))
        }) && path.is_file()
        {
            return path;
        }
        // Local build directories, in the documented order.
        let mut roots = Vec::new();
        if let Some(path) = std::env::var_os("CARGO_TARGET_DIR") {
            roots.push(PathBuf::from(path));
        }
        roots.push(
            std::env::var_os("CARGO_MANIFEST_DIR")
                .map(|dir| PathBuf::from(dir).join("../target"))
                .unwrap_or_else(|| PathBuf::from("target")),
        );
        roots.push(PathBuf::from("/opt/target"));
        roots
            .iter()
            .flat_map(|root| ["debug", "release"].map(|profile| root.join(profile).join("galla")))
            .find(|path| path.is_file())
            .unwrap_or_else(|| PathBuf::from("galla"))
    }

    /// The default Bubblewrap backend path when not configured.
    pub fn default_backend() -> PathBuf {
        PathBuf::from("/usr/bin/bwrap")
    }
}

/// The default sandbox write root: everything the agent writes stays under it.
pub const DEFAULT_WRITE_ROOT: &str = "/workspace";

/// Operator-selected shell filters and the OS-confined sandbox write root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolPolicy {
    /// Shell command strings containing any of these substrings are forbidden.
    pub shell_deny_substrings: Vec<String>,
    /// Shell command strings starting with any of these prefixes are forbidden.
    pub shell_deny_prefixes: Vec<String>,
    /// The sandbox write root under which all writes are confined.
    pub write_root: String,
}

impl ToolPolicy {
    /// Default scope without categorical command-name restrictions.
    pub fn minimum() -> Self {
        ToolPolicy {
            shell_deny_substrings: Vec::new(),
            shell_deny_prefixes: Vec::new(),
            write_root: DEFAULT_WRITE_ROOT.to_owned(),
        }
    }

    /// Parses operator-selected filters and scope from `[tool_policy]`.
    fn from_policy_table(raw: &RawToolPolicy) -> Result<Self> {
        let mut policy = Self::minimum();
        policy
            .shell_deny_substrings
            .extend(raw.shell_deny_substrings.iter().cloned());
        policy
            .shell_deny_prefixes
            .extend(raw.shell_deny_prefixes.iter().cloned());
        if let Some(write_root) = &raw.write_root {
            if write_root.is_empty() {
                return Err(Error::Config {
                    path: None,
                    reason: "tool_policy.write_root must not be empty".to_owned(),
                });
            }
            policy.write_root = write_root.clone();
        }
        Ok(policy)
    }

    /// A stable identity derived from the enforced policy, bound into every
    /// sandbox request so the request can be traced back to the policy it ran
    /// under.
    pub fn identity(&self) -> String {
        use sha2::{Digest, Sha256};
        let mut entries = Vec::new();
        entries.push(("write_root".to_owned(), self.write_root.clone()));
        for substring in &self.shell_deny_substrings {
            entries.push(("deny-substring".to_owned(), substring.clone()));
        }
        for prefix in &self.shell_deny_prefixes {
            entries.push(("deny-prefix".to_owned(), prefix.clone()));
        }
        entries.sort();
        let mut bytes = Vec::new();
        for (key, value) in entries {
            bytes.extend_from_slice(key.as_bytes());
            bytes.push(0u8);
            bytes.extend_from_slice(value.as_bytes());
            bytes.push(0u8);
        }
        format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
    }

    /// Reports whether a shell command string is permitted by this policy.
    pub fn shell_permitted(&self, command: &str) -> bool {
        if self
            .shell_deny_prefixes
            .iter()
            .any(|prefix| command.trim_start().starts_with(prefix.as_str()))
        {
            return false;
        }
        !self
            .shell_deny_substrings
            .iter()
            .any(|substring| command.contains(substring.as_str()))
    }
}

impl Default for ToolPolicy {
    fn default() -> Self {
        Self::minimum()
    }
}

/// The validated, in-memory configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Pinned shared backends, including external agents kept out of `models`.
    pub shared_profiles: BTreeMap<String, sav::registry::ResolvedProfile>,
    /// Installed, pinned ACP launchers selectable alongside native models.
    pub external_acp: BTreeMap<String, AcpProfile>,
    /// Pinned effect runtimes for shared providers with an inference-only host adapter.
    pub hosted_acp: BTreeMap<String, HostedAcp>,
    /// The configuration schema version.
    pub schema_version: u32,
    /// The working directory the agent operates in.
    pub working_directory: PathBuf,
    /// The provider to fall back to when no model is active. Used to find a
    /// default model for that provider when the provider reports no active
    /// model; a fall-back only, never overriding an active model, an explicit
    /// selection, or a single configured model.
    pub default_provider: ModelProvider,
    /// The default thinking effort.
    pub default_thinking_effort: sav::ReasoningEffort,
    /// The selectable models.
    pub models: Vec<Model>,
    /// The tool authority policy.
    pub tool_policy: crate::tools::ToolPolicy,
    /// Per-language tool-chain enablement. `Generic` is always present and is
    /// never represented here; every configurable profile defaults to `Auto`.
    pub tool_profiles: BTreeMap<ToolProfile, ProfileSetting>,
    /// The sandbox boundary paths.
    pub sandbox: SandboxPaths,
    /// The UI theme for the terminal shell. Defaults to `dark`; `light` is
    /// the built-in alternative for light terminals.
    pub theme: crate::tui::Theme,
}

/// The intermediate TOML shape; validated into [`Config`] by [`Config::validate`].
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(skip)]
    shared_profiles: BTreeMap<String, sav::registry::ResolvedProfile>,
    schema_version: u32,
    #[serde(default)]
    working_directory: Option<String>,
    /// The provider to fall back to when no model is active. Required; the
    /// fall-back is resolved to a model by querying that provider for its active
    /// model and, when there is none, using the provider's configured default
    /// model.
    default_provider: ModelProvider,
    #[serde(default)]
    default_thinking_effort: Option<String>,
    #[serde(default)]
    models: Vec<RawModel>,
    #[serde(default)]
    external_acp: BTreeMap<String, AcpProfile>,
    #[serde(default)]
    hosted_acp: BTreeMap<String, HostedAcp>,
    #[serde(default)]
    registry: Option<RegistryConfig>,
    #[serde(default)]
    sandbox: RawSandbox,
    #[serde(default)]
    tool_policy: RawToolPolicy,
    // Language tool profiles keyed by their id (`python`, `rust`, ...); `generic`
    // is always on and never configured. Unknown names are rejected in `validate`.
    #[serde(default)]
    tool_profiles: BTreeMap<String, ProfileSetting>,
    /// The UI theme name (`dark` by default, `light` for a light terminal).
    #[serde(default)]
    theme: Option<String>,
}

/// A provider's installed ACP effect runtime, not a second model definition.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostedAcp {
    /// Absolute path of the system runtime visible in Galla.
    pub executable: PathBuf,
    /// Required SHA-256 identity of that executable.
    pub sha256: String,
}

fn valid_runtime_pin(executable: &Path, digest: &str) -> bool {
    executable.is_absolute()
        && digest.strip_prefix("sha256:").is_some_and(|hex| {
            hex.len() == 64
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
        })
}

/// Shell-free named ACP process configuration.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AcpProfile {
    pub executable: PathBuf,
    pub sha256: String,
    #[serde(default)]
    pub arguments: Vec<String>,
    #[serde(default)]
    pub environment: BTreeMap<String, String>,
    /// Native model ID for the optional Copilot inference relay.
    pub inference_model: Option<String>,
}

fn shared_session_backend<'a>(
    profile: &'a sav::registry::ResolvedProfile,
    hosted: &BTreeMap<String, HostedAcp>,
) -> Option<&'a sav::registry::ExternalAgent> {
    use sav::registry::{Backend, ExternalProvider};
    match &profile.profile.backend {
        Backend::ExternalAgent(agent)
            if profile.profile.enabled
                && (hosted.contains_key(agent.provider.as_str())
                    || matches!(
                        agent.provider,
                        ExternalProvider::Copilot | ExternalProvider::Gemini
                    )) =>
        {
            Some(agent)
        }
        _ => None,
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RegistryConfig {
    path: Option<PathBuf>,
    default_model: Option<String>,
    #[serde(default)]
    profiles: Vec<String>,
}

#[derive(Debug, Deserialize)]
struct RawModel {
    id: String,
    #[serde(default)]
    is_default: bool,
    #[serde(flatten)]
    native: sav::registry::NativeModel,
}

impl std::ops::Deref for RawModel {
    type Target = sav::registry::NativeModel;
    fn deref(&self) -> &Self::Target {
        &self.native
    }
}

/// The configured per-call execution resource limits.
///
/// These carry the exact closed `galla::protocol::Resources` wire shape, so
/// the configured limits are validated against the runner's safe maxima and
/// bound into every sandbox request unchanged. Omissions use the built-in
/// [`crate::sandbox::default_resources`]; an optional field set to `null`
/// explicitly disables that optional limit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SandboxLimits {
    /// The wall-time bound in milliseconds for one sandbox invocation.
    pub wall_time_ms: u64,
    /// The combined stdout/stderr byte bound for one sandbox invocation.
    pub max_output_bytes: u64,
    /// The process-count bound observed within one invocation.
    pub max_processes: u64,
    /// The open-file descriptor bound (`RLIMIT_NOFILE`) for the sandbox.
    pub max_files: u64,
    /// The maximum single-file write size (`RLIMIT_FSIZE`); `None` disables
    /// the per-file byte bound.
    pub max_file_bytes: Option<u64>,
    /// The payload stack size (`RLIMIT_STACK`, the `ulimit -s` knob); `None`
    /// disables the explicit stack bound. The compiler thread-stack remedy
    /// `RUST_MIN_STACK` only works when the rlimit admits it, so the default
    /// is generous; an explicit value never exceeds the runner's safe maximum.
    pub max_stack_bytes: Option<u64>,
    /// The scratch tmpfs byte bound (`max_scratch_bytes`); always present,
    /// the wire field is required.
    pub max_scratch_bytes: u64,
    /// The native Cargo cache byte bound (`max_cache_bytes`); `None`
    /// disables the cache size bound.
    pub max_cache_bytes: Option<u64>,
}

impl Default for SandboxLimits {
    fn default() -> Self {
        SandboxLimits::from(crate::sandbox::default_resources())
    }
}

impl From<galla::protocol::Resources> for SandboxLimits {
    fn from(resources: galla::protocol::Resources) -> Self {
        SandboxLimits {
            wall_time_ms: resources.wall_time_ms,
            max_output_bytes: resources.max_output_bytes,
            max_processes: resources.max_processes,
            max_files: resources.max_files,
            max_file_bytes: resources.max_file_bytes,
            max_stack_bytes: resources.max_stack_bytes,
            max_scratch_bytes: resources.max_scratch_bytes,
            max_cache_bytes: resources.max_cache_bytes,
        }
    }
}

impl From<SandboxLimits> for galla::protocol::Resources {
    fn from(limits: SandboxLimits) -> Self {
        galla::protocol::Resources {
            wall_time_ms: limits.wall_time_ms,
            max_output_bytes: limits.max_output_bytes,
            max_processes: limits.max_processes,
            max_files: limits.max_files,
            max_file_bytes: limits.max_file_bytes,
            max_stack_bytes: limits.max_stack_bytes,
            max_scratch_bytes: limits.max_scratch_bytes,
            max_cache_bytes: limits.max_cache_bytes,
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSandbox {
    #[serde(default)]
    runner: Option<String>,
    #[serde(default)]
    backend: Option<String>,
    /// The optional per-call execution limits. Omissions use the built-in
    /// defaults; a `null` value disables that optional bound. TOML has no
    /// `null` literal, so omission is the explicit-disable expression for
    /// the optional fields.
    #[serde(default)]
    wall_time_ms: Option<u64>,
    #[serde(default)]
    max_output_bytes: Option<u64>,
    #[serde(default)]
    max_processes: Option<u64>,
    #[serde(default)]
    max_files: Option<u64>,
    #[serde(default)]
    max_file_bytes: Option<u64>,
    /// The payload stack size (`RLIMIT_STACK`, the `ulimit -s` knob). Absent
    /// resolves to the built-in default; an explicit value is bounded by the
    /// runner's safe maximum.
    #[serde(default)]
    max_stack_bytes: Option<u64>,
    #[serde(default)]
    max_scratch_bytes: Option<u64>,
    #[serde(default)]
    max_cache_bytes: Option<u64>,
}

impl RawSandbox {
    /// Resolves the configured per-call execution limits, validating each
    /// configured value against the runner's safe maxima.
    ///
    /// Every required limit must be nonzero and no greater than the runner's
    /// safe maximum; an optional limit may be `null` to explicitly disable
    /// that bound. The resolution mirrors [`crate::sandbox::default_resources`]
    /// for omissions, so an unset table is the built-in default.
    fn limits(&self) -> std::result::Result<SandboxLimits, String> {
        let defaults = SandboxLimits::default();
        let mut limits = defaults.clone();
        for (name, value, maximum, slot) in [
            (
                "wall_time_ms",
                self.wall_time_ms,
                galla::protocol::MAX_WALL_TIME_MS,
                &mut limits.wall_time_ms,
            ),
            (
                "max_output_bytes",
                self.max_output_bytes,
                galla::protocol::MAX_OUTPUT_BYTES,
                &mut limits.max_output_bytes,
            ),
            (
                "max_processes",
                self.max_processes,
                galla::protocol::MAX_PROCESSES,
                &mut limits.max_processes,
            ),
            (
                "max_files",
                self.max_files,
                galla::protocol::MAX_FILES,
                &mut limits.max_files,
            ),
            (
                "max_scratch_bytes",
                self.max_scratch_bytes,
                galla::protocol::MAX_SCRATCH_BYTES,
                &mut limits.max_scratch_bytes,
            ),
        ] {
            if let Some(value) = value {
                if value == 0 || value > maximum {
                    return Err(format!(
                        "sandbox limit {name} must be nonzero and no greater than the safe maximum {maximum}"
                    ));
                }
                *slot = value;
            }
        }
        for (name, value, maximum, slot) in [
            (
                "max_file_bytes",
                self.max_file_bytes,
                galla::protocol::MAX_FILE_BYTES,
                &mut limits.max_file_bytes,
            ),
            (
                "max_stack_bytes",
                self.max_stack_bytes,
                galla::protocol::MAX_STACK_BYTES,
                &mut limits.max_stack_bytes,
            ),
            (
                "max_cache_bytes",
                self.max_cache_bytes,
                galla::protocol::MAX_CACHE_BYTES,
                &mut limits.max_cache_bytes,
            ),
        ] {
            if let Some(value) = value {
                if value == 0 || value > maximum {
                    return Err(format!(
                        "sandbox limit {name} must be nonzero and no greater than the safe maximum {maximum}"
                    ));
                }
                *slot = Some(value);
            }
        }
        Ok(limits)
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawToolPolicy {
    #[serde(default)]
    shell_deny_substrings: Vec<String>,
    #[serde(default)]
    shell_deny_prefixes: Vec<String>,
    #[serde(default)]
    write_root: Option<String>,
}

impl Config {
    /// Loads and validates the configuration at `path`.
    pub fn load(path: &Path) -> Result<Config> {
        Self::load_with_registry(path, None)
    }

    /// Loads config with a CLI-level explicit registry override.
    pub fn load_with_registry(path: &Path, registry_path: Option<&Path>) -> Result<Config> {
        Self::load_with_defaults(path, registry_path, None)
    }

    /// Loads a workspace configuration using `workspace` as the default project
    /// and working directory instead of the host process's current directory.
    pub fn load_for_workspace(path: &Path, workspace: &Path) -> Result<Config> {
        Self::load_with_defaults(path, None, Some(workspace))
    }

    fn load_with_defaults(
        path: &Path,
        registry_path: Option<&Path>,
        workspace: Option<&Path>,
    ) -> Result<Config> {
        let project_directory =
            || workspace.map_or_else(std::env::current_dir, |path| Ok(path.to_path_buf()));
        let contents = read_configuration(path)?;
        let mut raw: RawConfig = toml::from_str(&contents).map_err(|error: toml::de::Error| {
            configuration_parse_error(path, &contents, error.span())
        })?;
        let import_all = raw.registry.is_some()
            || registry_path.is_some()
            || (raw.models.is_empty() && raw.external_acp.is_empty());
        {
            let registry = raw.registry.take().unwrap_or_default();
            let base = path.parent().unwrap_or(Path::new("."));
            let cwd = project_directory()
                .map_err(|source| io_error("resolve registry project directory", None, source))?;
            let mut paths = sav::registry::RegistryPaths::for_project(&cwd);
            if !import_all {
                paths.project = None;
            }
            paths.explicit = registry_path.map(Path::to_path_buf).or_else(|| {
                registry
                    .path
                    .map(|p| if p.is_absolute() { p } else { base.join(p) })
            });
            let resolved = paths.load()?;
            if let Some((id, provider)) = resolved.profiles().find_map(|profile| {
                let agent = shared_session_backend(profile, &raw.hosted_acp)?;
                (raw.external_acp.contains_key(&profile.name)
                    || raw.models.iter().any(|model| model.id == profile.name))
                .then_some((&profile.name, agent.provider))
            }) {
                let label = if provider == sav::registry::ExternalProvider::Copilot {
                    "Copilot"
                } else {
                    provider.as_str()
                };
                return Err(Error::Config {
                    path: Some(path.display().to_string()),
                    reason: format!(
                        "local model or launcher ID `{id}` conflicts with a shared {label} profile; use a different local ID"
                    ),
                });
            }
            let names = if registry.profiles.is_empty() {
                resolved
                    .profiles()
                    .filter(|p| {
                        p.profile.enabled
                            && (import_all || shared_session_backend(p, &raw.hosted_acp).is_some())
                    })
                    .map(|p| p.name.clone())
                    .collect::<Vec<_>>()
            } else {
                registry.profiles
            };
            for name in names {
                if raw.models.iter().any(|model| model.id == name)
                    || raw.shared_profiles.contains_key(&name)
                {
                    return Err(Error::Config {
                        path: Some(path.display().to_string()),
                        reason: format!("duplicate local/shared model id `{name}`"),
                    });
                }
                let profile = resolved.resolve(&name)?;
                if let sav::registry::Backend::Native(native) = &profile.profile.backend {
                    raw.models.push(RawModel {
                        id: name.clone(),
                        is_default: false,
                        native: native.clone(),
                    });
                }
                raw.shared_profiles.insert(name, profile);
            }
            if let Some(name) = registry.default_model {
                let model = raw
                    .models
                    .iter_mut()
                    .find(|model| {
                        model.id == name
                            && model.provider == raw.default_provider
                            && raw.shared_profiles.contains_key(&name)
                    })
                    .ok_or_else(|| Error::Config {
                        path: Some(path.display().to_string()),
                        reason: format!(
                            "registry.default_model `{name}` must reference a retained enabled native shared profile of default_provider `{}`",
                            raw.default_provider
                        ),
                    })?;
                model.is_default = true;
            }
        }
        for model in &mut raw.models {
            sav::registry::validate_profile_name(&model.id)?;
            model.native.validate().map_err(|error| Error::Config {
                path: Some(path.display().to_string()),
                reason: error.to_string(),
            })?;
        }
        Config::validate(raw, path, workspace)
    }

    /// Validates the parsed configuration against the working directory and the
    /// model/effort/tool-policy invariants.
    fn validate(raw: RawConfig, path: &Path, workspace: Option<&Path>) -> Result<Config> {
        if raw.schema_version != SCHEMA_VERSION {
            return Err(Error::Config {
                path: Some(path.to_string_lossy().into_owned()),
                reason: format!(
                    "schema_version must be {SCHEMA_VERSION}, not {}",
                    raw.schema_version
                ),
            });
        }

        let working_directory = match &raw.working_directory {
            Some(value) => PathBuf::from(value),
            None => workspace
                .map_or_else(std::env::current_dir, |path| Ok(path.to_path_buf()))
                .map_err(|source| io_error("resolve current working directory", None, source))?,
        };
        if !working_directory.is_absolute() {
            return Err(Error::Config {
                path: Some(path.to_string_lossy().into_owned()),
                reason: format!(
                    "working_directory `{}` must be an absolute path",
                    working_directory.display()
                ),
            });
        }
        if !working_directory.is_dir() {
            return Err(Error::Config {
                path: Some(path.to_string_lossy().into_owned()),
                reason: format!(
                    "working_directory `{}` must be an existing directory",
                    working_directory.display()
                ),
            });
        }

        if raw.models.is_empty() && raw.shared_profiles.is_empty() && raw.external_acp.is_empty() {
            return Err(Error::Config {
                path: Some(path.to_string_lossy().into_owned()),
                reason: "configure at least one [[models]] entry, named [external_acp.ID] launcher, or shared profile".to_owned(),
            });
        }

        let mut models = Vec::with_capacity(raw.models.len());
        let mut seen_ids = std::collections::BTreeSet::new();
        for (index, model) in raw.models.iter().enumerate() {
            if !seen_ids.insert(model.id.clone()) {
                return Err(Error::Config {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: format!("duplicate model id `{}` at models[{index}]", model.id),
                });
            }
            models.push(Model {
                id: model.id.clone(),
                provider: model.provider,
                base_url: model.base_url.clone(),
                model: model.model.clone(),
                is_default: model.is_default,
                context_limit: model.context_limit,
                response_reserve: model.response_reserve,
                deadline_secs: model.deadline_secs,
                max_attempts: model.max_attempts,
                retry_base_delay_secs: model.retry_base_delay_secs,
                retry_max_delay_secs: model.retry_max_delay_secs,
                cadence_timeout_secs: model.cadence_timeout_secs,
            });
        }

        for (id, agent) in &raw.external_acp {
            sav::registry::validate_profile_name(id)?;
            if !seen_ids.insert(id.clone()) || raw.shared_profiles.contains_key(id) {
                return Err(Error::Config {
                    path: Some(path.display().to_string()),
                    reason: format!("external_acp.{id} must have a unique model ID"),
                });
            }
            if !valid_runtime_pin(&agent.executable, &agent.sha256)
                || agent.arguments.iter().any(|arg| arg.contains('\0'))
                || agent.environment.iter().any(|(name, value)| {
                    let mut bytes = name.bytes();
                    !bytes
                        .next()
                        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_')
                        || !bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_')
                        || value.contains('\0')
                })
                || agent
                    .inference_model
                    .as_ref()
                    .is_some_and(|id| !models.iter().any(|model| &model.id == id))
            {
                return Err(Error::Config {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: format!(
                        "external_acp.{id} requires an absolute executable, lowercase sha256 digest, literal NUL-free arguments, portable environment names and NUL-free values, and an existing inference model if specified"
                    ),
                });
            }
        }

        for (provider, runtime) in &raw.hosted_acp {
            if !matches!(
                provider.as_str(),
                "copilot" | "gemini" | "claude" | "llama-cli" | "custom-script"
            ) || !valid_runtime_pin(&runtime.executable, &runtime.sha256)
            {
                return Err(Error::Config {
                    path: Some(path.display().to_string()),
                    reason: format!(
                        "hosted_acp.{provider} requires a known external provider, an absolute executable and a lowercase SHA-256 pin"
                    ),
                });
            }
        }

        let default_thinking_effort = match &raw.default_thinking_effort {
            Some(value) => sav::ReasoningEffort::from_str(value).map_err(|_| {
                Error::Config {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: format!(
                        "default_thinking_effort `{value}` is invalid; expected none, minimal, low, medium, high, xhigh, or max"
                    ),
                }
            })?,
            None => sav::ReasoningEffort::Medium,
        };

        // At most one default model per provider: the per-provider default is a
        // fall-back for that provider's endpoint, so two defaults for one
        // provider would be ambiguous.
        let mut default_seen = std::collections::BTreeSet::new();
        for model in models.iter() {
            if model.is_default && !default_seen.insert(model.provider.to_string()) {
                return Err(Error::Config {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: format!(
                        "duplicate is_default model for provider `{}`; at most one \
                         [[models]] entry per provider may be marked default",
                        model.provider
                    ),
                });
            }
        }
        // The default provider must name at least one configured model, or the
        // fall-back can never resolve to a model.
        if !models
            .iter()
            .any(|model| model.provider == raw.default_provider)
            && !models.is_empty()
        {
            return Err(Error::Config {
                path: Some(path.to_string_lossy().into_owned()),
                reason: format!(
                    "default_provider `{}` has no [[models]] entry; configure a model for \
                     it or set default_provider to a provider that has one",
                    raw.default_provider
                ),
            });
        }

        let tool_policy = crate::tools::ToolPolicy::from_policy_table(&raw.tool_policy)?;

        let mut tool_profiles: BTreeMap<ToolProfile, ProfileSetting> = BTreeMap::new();
        for (name, setting) in &raw.tool_profiles {
            match ToolProfile::from_id(name) {
                Some(ToolProfile::Generic) => {}
                Some(profile) => {
                    tool_profiles.insert(profile, *setting);
                }
                None => {
                    return Err(Error::Config {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason: format!(
                            "unknown tool profile `{name}` in `[tool_profiles]`; expected one of
                             generic, python, rust, javascript, go, c"
                        ),
                    });
                }
            }
        }

        let themes_dir = crate::tui::theme_files::themes_dir_for_config(path);
        let theme =
            match raw.theme.as_deref() {
                None => crate::tui::Theme::default(),
                Some(name) => crate::tui::theme_files::load(name, themes_dir.as_deref()).map_err(
                    |reason| Error::Config {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason,
                    },
                )?,
            };

        Ok(Config {
            shared_profiles: raw.shared_profiles,
            external_acp: raw.external_acp,
            hosted_acp: raw.hosted_acp,
            schema_version: SCHEMA_VERSION,
            working_directory,
            default_provider: raw.default_provider,
            default_thinking_effort,
            models,
            tool_policy,
            theme,
            sandbox: {
                let sandbox = &raw.sandbox;
                SandboxPaths {
                    runner: sandbox
                        .runner
                        .clone()
                        .map(PathBuf::from)
                        .unwrap_or_else(SandboxPaths::default_runner),
                    backend: sandbox
                        .backend
                        .clone()
                        .map(PathBuf::from)
                        .unwrap_or_else(SandboxPaths::default_backend),
                    limits: sandbox.limits().map_err(|reason| Error::Config {
                        path: Some(path.to_string_lossy().into_owned()),
                        reason,
                    })?,
                }
            },
            tool_profiles,
        })
    }

    /// Builds an in-memory configuration, used by tests and by the CLI overrides.
    pub fn from_parts(
        working_directory: PathBuf,
        default_provider: ModelProvider,
        mut models: Vec<Model>,
        tool_policy: crate::tools::ToolPolicy,
    ) -> Result<Config> {
        for model in &mut models {
            sav::registry::validate_profile_name(&model.id)?;
            let mut native = model.native();
            native.validate()?;
            model.base_url = native.base_url;
        }
        if !models
            .iter()
            .any(|model| model.provider == default_provider)
        {
            return Err(Error::Config {
                path: None,
                reason: format!("default_provider `{default_provider}` has no [[models]] entry"),
            });
        }
        let tool_profiles = ToolProfile::CONFIGURABLE
            .iter()
            .copied()
            .map(|profile| (profile, ProfileSetting::Auto))
            .collect();
        Ok(Config {
            shared_profiles: BTreeMap::new(),
            external_acp: BTreeMap::new(),
            hosted_acp: BTreeMap::new(),
            schema_version: SCHEMA_VERSION,
            working_directory,
            default_provider,
            default_thinking_effort: sav::ReasoningEffort::Medium,
            models,
            tool_policy,
            tool_profiles,
            sandbox: SandboxPaths::default(),
            theme: crate::tui::Theme::default(),
        })
    }

    /// The model matching a selector, when present.
    pub fn model(&self, id: &str) -> Option<&Model> {
        self.models.iter().find(|model| model.id == id)
    }

    /// Pinned shared native/external identity for explicit frontend dispatch.
    pub fn shared_profile(&self, id: &str) -> Option<&sav::registry::ResolvedProfile> {
        self.shared_profiles.get(id)
    }

    /// IDs available to the native and external session picker.
    pub fn selection_ids(&self) -> impl Iterator<Item = &str> {
        self.models
            .iter()
            .map(|model| model.id.as_str())
            .chain(self.external_session_ids())
    }

    fn external_session_ids(&self) -> impl Iterator<Item = &str> {
        self.external_acp.keys().map(String::as_str).chain(
            self.shared_profiles
                .values()
                .filter(|profile| shared_session_backend(profile, &self.hosted_acp).is_some())
                .map(|profile| profile.name.as_str()),
        )
    }

    /// Resolves an external session selection without inspecting executables
    /// or granting launch authority. A sole selectable external profile is
    /// the implicit default when there are no native models.
    pub fn external_session_id(&self, explicit: Option<&str>) -> Option<&str> {
        let mut ids = self.external_session_ids();
        if let Some(id) = explicit {
            ids.find(|available| *available == id)
        } else if self.models.is_empty() {
            let first = ids.next()?;
            ids.next().is_none().then_some(first)
        } else {
            None
        }
    }

    pub(crate) fn shared_session_backend(&self, id: &str) -> Option<&sav::registry::ExternalAgent> {
        self.shared_profile(id)
            .and_then(|profile| shared_session_backend(profile, &self.hosted_acp))
    }

    /// The configured models for the default provider, in configuration order.
    /// Used to resolve the per-provider default-model fall-back.
    pub fn default_provider_models(&self) -> Vec<&Model> {
        self.models
            .iter()
            .filter(|model| model.provider == self.default_provider)
            .collect()
    }

    /// The default provider's default model, when exactly one entry for that
    /// provider is marked `is_default`. `None` when there is none (several
    /// models with no active one defer to the user).
    pub fn default_model(&self) -> Option<&Model> {
        self.models
            .iter()
            .find(|model| model.provider == self.default_provider && model.is_default)
    }
}

/// The outcome of active-model-first selection for a session.
///
/// The precedence is: an explicit selection (rule 1), a loaded provider model
/// matching a configured entry (rule 2), a single configured model (rule 3), and
/// otherwise a fall-back (rule 4). A fall-back selects the default provider's
/// default model when the provider has no active model; when the default
/// provider has several configured models and no active one, the session must
/// defer (interactive) or fail (headless) rather than guess.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Select {
    /// The user explicitly chose this model; it is used exactly as selected.
    Explicit(String),
    /// A configured entry whose provider model name matches the provider's
    /// already-loaded model: selected with no load/switch, announced via
    /// `reason` and `loaded`.
    Active {
        model_id: String,
        reason: String,
        loaded: String,
    },
    /// Exactly one model is configured: auto-selected as a convenience.
    Single { model_id: String },
    /// The default provider reports no active model and its default model is
    /// configured: selected as the fall-back, announcing that the default model
    /// is loaded (the provider may need to load it; the session waits for it).
    /// `reason` is the announcement; `loaded` is the provider-facing model name.
    Default {
        model_id: String,
        reason: String,
        loaded: String,
    },
    /// The default provider reports no active model and there is no single
    /// default model to fall back to: the session must defer (interactive) or
    /// fail (headless) rather than guess.
    NeedsSelection,
}

/// Probes each distinct configured provider endpoint for its already-loaded
/// model, returning `base_url -> loaded provider model name`.
///
/// The probe is bounded, read-only, and loopback-only: it reuses the transport's
/// endpoint authority (numeric loopback only) and a short probe deadline, and it
/// sends no inference and requests no model switch. A down, timed-out, malformed,
/// or empty provider yields no entry for that endpoint, so the caller falls
/// through to the next selection rule rather than failing startup.
pub fn probe_active_models(config: &Config) -> std::collections::BTreeMap<String, String> {
    probe_active_models_cancellable(config, &sav::CancellationToken::new())
}

fn matches_loaded_model(model: &Model, loaded: &str) -> bool {
    loaded == model.model
        || (model.provider == ModelProvider::Ollama
            && model
                .model
                .rsplit('/')
                .next()
                .is_some_and(|name| !name.contains([':', '@']))
            && loaded == format!("{}:latest", model.model))
}

pub(crate) fn probe_active_models_cancellable(
    config: &Config,
    cancellation: &sav::CancellationToken,
) -> std::collections::BTreeMap<String, String> {
    // A single configured model auto-selects (the default provider's only
    // model) identically whether or not it is active, so no active probe is
    // needed — and skipping it keeps a single-model startup free of provider I/O
    // (and its pinned request sequence). When the single model is already
    // loaded, the provider reuses it on the first request and pays no switch;
    // the probe would only add up to its deadline to startup to announce that.
    // Several configured models need the probe to find an active one to reuse.
    if config.models.len() <= 1 {
        return std::collections::BTreeMap::new();
    }
    const PROBE_DEADLINE: std::time::Duration = std::time::Duration::from_secs(5);
    const PROBE_RESPONSE_BYTES: usize = 1024 * 1024;
    let mut active = std::collections::BTreeMap::new();
    let mut visited = std::collections::BTreeSet::new();
    for model in config.default_provider_models() {
        if cancellation.is_cancelled() {
            break;
        }
        if !visited.insert(&model.base_url) {
            continue;
        }
        // A dedicated, short-deadline transport bounds the probe so a wedged
        // provider cannot stall startup; it carries no watchdogs and is used
        // only for this single read-only metadata GET.
        let probe = match sav::DirectModelTransport::new(
            model.provider.to_agent_provider(),
            &model.base_url,
            PROBE_DEADLINE,
            PROBE_RESPONSE_BYTES,
        ) {
            Ok(transport) => transport,
            Err(error) => {
                tracing::debug!(%error, "active-model endpoint unavailable");
                continue;
            }
        };
        match probe.loaded_model(cancellation) {
            Ok(Some(loaded)) => {
                active.insert(model.base_url.clone(), loaded);
            }
            Ok(None) => {}
            Err(error) => tracing::debug!(%error, "active-model discovery unavailable"),
        }
    }
    active
}

/// Resolves the session model by the documented precedence from
/// `Config::models` and the active provider models.
///
/// `active` maps `base_url -> loaded provider model name` (see
/// [`probe_active_models`]). An explicit selection is returned unchanged; a
/// single configured model is returned as [`Select::Single`]; a unique active
/// match by provider model name is returned as [`Select::Active`]; the default
/// provider's default model (used only when the provider reports no active
/// model) is returned as [`Select::Default`]; and several configured models for
/// the default provider with no active match and no single default return
/// [`Select::NeedsSelection`].
pub fn select_active_model(
    config: &Config,
    explicit: Option<&str>,
    active: &std::collections::BTreeMap<String, String>,
) -> Select {
    if let Some(id) = explicit {
        return Select::Explicit(id.to_owned());
    }
    if config.models.len() == 1 {
        return Select::Single {
            model_id: config.models[0].id.clone(),
        };
    }
    // Only models configured for the default provider are ever auto-selected:
    // the default provider is the provider the session falls back to, so its
    // already-loaded model is the one reused (with no switch) and its default
    // model is the one loaded as a fall-back. A model on any other provider is
    // an explicit choice only.
    let default_provider = config.default_provider;
    let default_provider_models: Vec<&Model> = config
        .models
        .iter()
        .filter(|model| model.provider == default_provider)
        .collect();
    if default_provider_models.len() == 1 {
        // The default provider has exactly one model. It is selected whether or
        // not it is active: when already loaded the provider reuses it with no
        // switch, and when not it is the single model the session loads.
        let model = &default_provider_models[0];
        return Select::Single {
            model_id: model.id.clone(),
        };
    }
    // Collect default-provider entries that match a loaded provider model,
    // grouped by the (base_url, provider model name) they matched. A unique
    // match selects that entry with no switch; more than one candidate is
    // ambiguous and falls to the default-model fall-back.
    let mut matched: Vec<(&Model, &str)> = Vec::new();
    let mut ambiguous = false;
    for model in default_provider_models.iter() {
        if let Some(loaded) = active.get(&model.base_url)
            && matches_loaded_model(model, loaded)
        {
            matched.push((model, loaded));
        }
    }
    if !matched.is_empty() {
        // Two distinct entries can match the same loaded model (e.g. duplicated
        // provider model name on one server); that is ambiguous.
        {
            let mut seen = std::collections::BTreeSet::new();
            for (model, loaded) in &matched {
                if !seen.insert((model.base_url.as_str(), loaded)) {
                    ambiguous = true;
                }
            }
        }
        if !ambiguous {
            let (model, loaded) = matched[0];
            return Select::Active {
                model_id: model.id.clone(),
                reason: format!("using already-loaded model `{loaded}` (no switch)"),
                loaded: loaded.to_owned(),
            };
        }
    }
    // No active model to reuse: fall back to the default provider's default
    // model when it is configured, otherwise defer to the user.
    match config.default_model() {
        Some(default) => Select::Default {
            model_id: default.id.clone(),
            reason: format!(
                "no active model detected; using default model `{}` for `{}`",
                default.id, default_provider
            ),
            loaded: default.model.clone(),
        },
        None => Select::NeedsSelection,
    }
}

/// Reports configured provider models that are loaded but not present in
/// `[[models]]`, so the caller can offer a ready-to-paste `[[models]]` entry.
pub fn unconfigured_active_models(
    config: &Config,
    active: &std::collections::BTreeMap<String, String>,
) -> Vec<(String, String)> {
    let mut unconfigured = Vec::new();
    for (base_url, loaded) in active.iter() {
        let configured = config
            .models
            .iter()
            .any(|model| &model.base_url == base_url && matches_loaded_model(model, loaded));
        if !configured {
            unconfigured.push((loaded.clone(), base_url.clone()));
        }
    }
    unconfigured
}

pub(crate) fn read_configuration(path: &Path) -> Result<String> {
    use std::os::unix::fs::OpenOptionsExt;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags((nix::fcntl::OFlag::O_NOFOLLOW | nix::fcntl::OFlag::O_NONBLOCK).bits())
        .open(path)
        .map_err(|source| {
            if source.kind() == std::io::ErrorKind::NotFound {
                Error::Config {
                    path: Some(path.to_string_lossy().into_owned()),
                    reason: format!(
                        "configuration file not found. {}",
                        crate::cli::CONFIG_CREATION_GUIDANCE
                    ),
                }
            } else {
                io_error("open configuration", Some(&path.to_string_lossy()), source)
            }
        })?;
    let metadata = file
        .metadata()
        .map_err(|source| io_error("inspect configuration descriptor", None, source))?;
    if !metadata.is_file() {
        return Err(Error::Config {
            path: Some(path.to_string_lossy().into_owned()),
            reason: "configuration must be a regular non-link file".to_owned(),
        });
    }
    if metadata.len() > MAX_CONFIG_BYTES {
        return Err(Error::Config {
            path: Some(path.to_string_lossy().into_owned()),
            reason: format!("configuration exceeds the {MAX_CONFIG_BYTES}-byte limit"),
        });
    }
    read_configuration_stream(file, path)
}

pub(crate) fn configuration_parse_error(
    path: &Path,
    contents: &str,
    span: Option<std::ops::Range<usize>>,
) -> Error {
    let offset = span.map_or(0, |range| range.start.min(contents.len()));
    let line = contents.as_bytes()[..offset]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count()
        + 1;
    Error::Config {
        path: Some(path.to_string_lossy().into_owned()),
        reason: format!(
            "invalid TOML or field types at line {line}; check syntax, field names and the schema-one configuration contract"
        ),
    }
}

fn read_configuration_stream(reader: impl std::io::Read, path: &Path) -> Result<String> {
    let mut bytes = Vec::new();
    reader
        .take(MAX_CONFIG_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| io_error("read configuration", Some(&path.to_string_lossy()), source))?;
    if bytes.len() as u64 > MAX_CONFIG_BYTES {
        return Err(Error::Config {
            path: Some(path.to_string_lossy().into_owned()),
            reason: format!("configuration exceeds the {MAX_CONFIG_BYTES}-byte read limit"),
        });
    }
    String::from_utf8(bytes).map_err(|_| Error::Config {
        path: Some(path.to_string_lossy().into_owned()),
        reason: "configuration must be valid UTF-8".into(),
    })
}

#[cfg(test)]
mod input_tests {
    use super::*;

    #[test]
    fn configuration_stream_growth_cannot_exceed_the_byte_bound() {
        let bytes = vec![b' '; MAX_CONFIG_BYTES as usize + 1];
        assert!(
            read_configuration_stream(std::io::Cursor::new(bytes), Path::new("config.toml"))
                .is_err()
        );
    }

    #[test]
    fn unset_sandbox_table_resolves_the_built_in_default_limits() {
        let raw = RawSandbox::default();
        assert_eq!(raw.limits().unwrap(), SandboxLimits::default());
        assert_eq!(
            SandboxLimits::default(),
            SandboxLimits::from(crate::sandbox::default_resources())
        );
    }

    #[test]
    fn configured_limits_are_bounded_and_never_exceed_the_safe_maxima() {
        let raw = RawSandbox {
            wall_time_ms: Some(60_000),
            max_output_bytes: Some(1 << 20),
            max_processes: Some(512),
            max_files: Some(256),
            max_file_bytes: Some(1 << 30),
            max_stack_bytes: Some(1 << 24),
            max_scratch_bytes: Some(1 << 31),
            max_cache_bytes: Some(1 << 32),
            ..RawSandbox::default()
        };
        let limits = raw.limits().unwrap();
        assert_eq!(limits.wall_time_ms, 60_000);
        assert_eq!(limits.max_processes, 512);
        assert_eq!(limits.max_files, 256);
        assert_eq!(limits.max_file_bytes, Some(1 << 30));
        assert_eq!(limits.max_stack_bytes, Some(1 << 24));
        assert_eq!(limits.max_cache_bytes, Some(1 << 32));
        // The wire conversion round-trips exactly.
        let resources = galla::protocol::Resources::from(limits.clone());
        assert_eq!(
            resources,
            galla::protocol::Resources {
                wall_time_ms: 60_000,
                max_output_bytes: 1 << 20,
                max_processes: 512,
                max_files: 256,
                max_file_bytes: Some(1 << 30),
                max_stack_bytes: Some(1 << 24),
                max_scratch_bytes: 1 << 31,
                max_cache_bytes: Some(1 << 32),
            }
        );
    }

    #[test]
    fn zero_or_oversized_limits_fail_closed_with_an_explicit_reason() {
        for raw in [
            RawSandbox {
                wall_time_ms: Some(0),
                ..RawSandbox::default()
            },
            RawSandbox {
                max_output_bytes: Some(galla::protocol::MAX_OUTPUT_BYTES + 1),
                ..RawSandbox::default()
            },
            RawSandbox {
                max_processes: Some(galla::protocol::MAX_PROCESSES + 1),
                ..RawSandbox::default()
            },
            RawSandbox {
                max_files: Some(galla::protocol::MAX_FILES + 1),
                ..RawSandbox::default()
            },
            RawSandbox {
                max_scratch_bytes: Some(0),
                ..RawSandbox::default()
            },
            RawSandbox {
                max_file_bytes: Some(galla::protocol::MAX_FILE_BYTES + 1),
                ..RawSandbox::default()
            },
            RawSandbox {
                max_stack_bytes: Some(0),
                ..RawSandbox::default()
            },
            RawSandbox {
                max_stack_bytes: Some(galla::protocol::MAX_STACK_BYTES + 1),
                ..RawSandbox::default()
            },
            RawSandbox {
                max_cache_bytes: Some(0),
                ..RawSandbox::default()
            },
        ] {
            let reason = raw.limits().unwrap_err();
            assert!(reason.contains("must be nonzero"), "{reason}");
            assert!(reason.contains("safe maximum"), "{reason}");
        }
    }
}
