//! Explicit external-agent classification, capability checks, and launch evidence.
//!
//! Every external-agent run advertises a coarse-grained assurance tier, fails
//! closed when the selected tier cannot enforce its required policy, and records
//! bounded launch evidence (exact executable, version, arguments, policy,
//! workspace, and artifacts). The module owns no effect authority: the host
//! still decides whether to launch the process. An [`ExternalAgentProfile`]
//! makes the classification and the execution-backend capability check an
//! explicit, required step, and an [`ExternalAgentAdapter`] admits structured
//! output into the common journal without conferring tool authority.

use serde::Serialize;

use super::execution_backend::Capabilities;
use super::{BackendClass, Event};
use crate::CancellationToken;

/// The maximum accepted serialized size of one captured VCS diff.
pub const MAX_ARTIFACT_EVIDENCE_BYTES: usize = 64 * 1024;
/// The maximum number of artifact paths recorded for one external-agent run.
pub const MAX_ARTIFACT_PATHS: usize = 64;

/// The coarse-grained assurance tier an external-agent run advertises.
///
/// The tier is a property of the run, not of the provider. A
/// [`ExternalAgentTier::HostAcknowledged`] run has no sandbox and relies on
/// the host environment for credential and network exclusion. A
/// [`ExternalAgentTier::Sandboxed`] run is inside an externally enforced
/// sandbox that enforces credential and network exclusion.
///
/// ```rust
/// use sav::runtime::ExternalAgentTier;
///
/// // The sandboxed tier requires a sandbox; the host-acknowledged tier does not.
/// assert!(ExternalAgentTier::Sandboxed.requires_sandbox());
/// assert!(!ExternalAgentTier::HostAcknowledged.requires_sandbox());
/// // Both tiers require credential and network exclusion.
/// assert!(ExternalAgentTier::Sandboxed.requires_credential_exclusion());
/// assert!(ExternalAgentTier::HostAcknowledged.requires_network_exclusion());
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ExternalAgentTier {
    /// The host has acknowledged the command, but no sandbox is enforced.
    /// Credential and network exclusion are required by the host environment.
    HostAcknowledged,
    /// The run is inside an externally enforced sandbox.
    /// Credential and network exclusion are enforced by the sandbox.
    Sandboxed,
}

impl ExternalAgentTier {
    /// Whether the tier requires an externally enforced sandbox.
    pub const fn requires_sandbox(self) -> bool {
        matches!(self, Self::Sandboxed)
    }

    /// Whether the tier requires credential exclusion.
    pub const fn requires_credential_exclusion(self) -> bool {
        true
    }

    /// Whether the tier requires network exclusion.
    pub const fn requires_network_exclusion(self) -> bool {
        true
    }

    /// The conservative policy name recorded when no separately authorized
    /// policy was stated.
    ///
    /// This names the tier's own baseline restrictions. It is not an approval:
    /// a run never gains an effect grant from its policy name, and a host with a
    /// separately authorized policy states it explicitly through
    /// [`ExternalAgentLaunch::with_policy`].
    pub const fn default_policy(self) -> &'static str {
        match self {
            Self::HostAcknowledged => "kvist-external-host-acknowledged",
            Self::Sandboxed => "kvist-external-sandboxed",
        }
    }
}

/// An explicit external-agent profile: the classification, the executable, and
/// the execution-backend capability check, stated together.
///
/// External agents stay distinct from Kvist-native model and broker execution:
/// a profile always classifies as [`BackendClass::ExternalAgent`], which never
/// mediates tool intents ([`BackendClass::mediates_tool_intents`]). The profile
/// is explicit data with no auto-approval: [`ExternalAgentProfile::admit`]
/// performs the mandatory execution-backend capability check and refuses when
/// the selected tier cannot enforce its required policy. Nothing in this module
/// launches a process or grants authority; the host still decides.
///
/// ```rust
/// use sav::runtime::{BackendClass, ExternalAgentProfile, ExternalAgentTier};
///
/// let profile = ExternalAgentProfile::new(
///     "copilot",
///     "/usr/bin/copilot",
///     Some("1.0"),
///     vec!["--prompt".to_string()],
///     "/workspace",
///     ExternalAgentTier::Sandboxed,
///     "kvist-external-sandboxed",
/// )
/// .unwrap();
/// // External agents are opaque and never mediated by the native loop.
/// assert_eq!(profile.class(), BackendClass::ExternalAgent);
/// assert!(!profile.class().mediates_tool_intents());
/// // Without the required sandbox the profile refuses; no host fallback runs.
/// assert!(profile.admit(None).is_err());
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ExternalAgentProfile {
    name: String,
    executable: String,
    version: Option<String>,
    arguments: Vec<String>,
    workspace: String,
    tier: ExternalAgentTier,
    policy: String,
}

impl ExternalAgentProfile {
    /// Builds a profile from explicit values. The name, executable, workspace,
    /// and policy must be non-blank and bounded; the version is optional and,
    /// when present, bounded and free of control characters.
    ///
    /// No provider auto-approval default exists: the caller states the tier and
    /// the policy explicitly, and [`ExternalAgentProfile::admit`] still performs
    /// the execution-backend capability check before anything can run.
    pub fn new(
        name: impl AsRef<str>,
        executable: impl AsRef<str>,
        version: Option<impl AsRef<str>>,
        arguments: Vec<String>,
        workspace: impl AsRef<str>,
        tier: ExternalAgentTier,
        policy: impl AsRef<str>,
    ) -> Result<Self, String> {
        let name = bounded_label(name.as_ref(), "profile name")?;
        let executable = bounded_label(executable.as_ref(), "executable")?;
        let workspace = bounded_label(workspace.as_ref(), "workspace")?;
        let policy = bounded_label(policy.as_ref(), "policy")?;
        let version = version
            .map(|version| bounded_label(version.as_ref(), "version"))
            .transpose()?;
        if arguments.len() > MAX_COMMAND_ARGUMENTS {
            return Err(format!(
                "the external-agent arguments exceed the accepted bound of {MAX_COMMAND_ARGUMENTS} \
                 entries"
            ));
        }
        let argument_bytes: usize = arguments.iter().map(String::len).sum();
        if argument_bytes > MAX_COMMAND_ARGUMENT_BYTES {
            return Err(format!(
                "the external-agent arguments exceed the accepted bound of \
                 {MAX_COMMAND_ARGUMENT_BYTES} bytes"
            ));
        }
        for argument in &arguments {
            if argument.chars().any(char::is_control) {
                return Err(
                    "the external-agent arguments must not contain control characters".to_owned(),
                );
            }
        }
        Ok(Self {
            name,
            executable,
            version,
            arguments,
            workspace,
            tier,
            policy,
        })
    }

    /// The backend classification this profile always advertises.
    ///
    /// It is always [`BackendClass::ExternalAgent`]: an opaque external agent is
    /// observed by its outer execution backend and never becomes a native
    /// transport or gains tool authority on its own.
    pub const fn class(&self) -> BackendClass {
        BackendClass::ExternalAgent
    }

    /// The advertised assurance tier.
    pub const fn tier(&self) -> ExternalAgentTier {
        self.tier
    }

    /// The profile's stable, explicitly stated name.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Performs the mandatory execution-backend capability check and returns the
    /// [`ExternalAgentLaunch`] for this profile, or refuses.
    ///
    /// `capabilities` is what the installed execution backend reported
    /// through its capability probe; `None` means no probe succeeded.
    /// Exclusions are derived from the probe, never from a host
    /// attestation: a [`ExternalAgentTier::Sandboxed`] run needs a
    /// backend whose verified capabilities are complete (mount,
    /// network, pid, ipc, uts, user namespaces plus session and
    /// parent-death signalling, so the whole process is confined),
    /// and every run needs a probe confirming credential and
    /// network exclusion. No unconstrained host execution is ever
    /// substituted.
    ///
    /// ```rust
    /// use sav::runtime::{Capabilities, ExternalAgentProfile, ExternalAgentTier, Namespaces};
    ///
    /// let profile = ExternalAgentProfile::new(
    ///     "copilot", "/usr/bin/copilot", None::<&str>, Vec::new(), "/workspace",
    ///     ExternalAgentTier::Sandboxed, "kvist-external-sandboxed",
    /// )
    /// .unwrap();
    /// // A backend that cannot confine the whole process is refused.
    /// assert!(profile.admit(None).is_err());
    /// let complete = Capabilities {
    ///     namespaces: Namespaces {
    ///         mount: true, network: true, pid: true, ipc: true, uts: true, user: true,
    ///     },
    ///     new_session: true,
    ///     parent_death_signal: true,
    /// };
    /// let launch = profile.admit(Some(complete)).unwrap();
    /// assert!(launch.launch(&sav::CancellationToken::new()).is_ok());
    /// ```
    pub fn admit(&self, capabilities: Option<Capabilities>) -> Result<ExternalAgentLaunch, String> {
        let Some(capabilities) = capabilities else {
            return Err(format!(
                "the external-agent profile `{}` advertises the {:?} tier, but no verified \
                 backend capability probe was supplied, so whole-process sandboxing cannot \
                 be confirmed; no unconstrained host execution is substituted",
                self.name, self.tier
            ));
        };
        if self.tier.requires_sandbox() && !capabilities.complete() {
            return Err(format!(
                "the external-agent profile `{}` advertises the {:?} tier, but the selected \
                 execution backend cannot confirm whole-process sandboxing; no unconstrained \
                 host execution is substituted",
                self.name, self.tier
            ));
        }
        if !capabilities.enforces_credential_exclusion() {
            return Err(format!(
                "the external-agent profile `{}` requires credential exclusion, which the \
                 verified backend capabilities do not confirm",
                self.name
            ));
        }
        if !capabilities.enforces_network_exclusion() {
            return Err(format!(
                "the external-agent profile `{}` requires network exclusion, which the \
                 verified backend capabilities do not confirm",
                self.name
            ));
        }
        ExternalAgentLaunch::new(
            self.tier,
            self.executable.clone(),
            self.version.clone(),
            self.arguments.clone(),
            self.workspace.clone(),
            Some(capabilities),
            Vec::new(),
            None,
        )
        .with_policy(&self.policy)
    }
}

/// The maximum number of literal command arguments recorded for one run.
///
/// This matches the component's rendered-argv bound so a profile cannot carry a
/// command line the supervisor would later refuse.
const MAX_COMMAND_ARGUMENTS: usize = 256;

/// The maximum total size of the literal command arguments for one run.
const MAX_COMMAND_ARGUMENT_BYTES: usize = 4 * 1024 * 1024;

/// Validates a non-blank, control-free, bounded label.
fn bounded_label(value: &str, what: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("the external-agent {what} must not be blank"));
    }
    if trimmed.chars().any(char::is_control) {
        return Err(format!(
            "the external-agent {what} must not contain control characters"
        ));
    }
    if trimmed.len() > MAX_LABEL_BYTES {
        return Err(format!(
            "the external-agent {what} exceeds the accepted bound of {MAX_LABEL_BYTES} bytes"
        ));
    }
    Ok(trimmed.to_owned())
}

/// The maximum accepted size of one profile label.
const MAX_LABEL_BYTES: usize = 2048;

/// One bounded structured-output record admitted from an external agent.
///
/// The record is untrusted peer data. It is mapped into the common journal event
/// stream and never becomes native tool intent or effect authority: a record
/// that claims tool authority is refused rather than translated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ExternalAgentRecord {
    /// Provider answer content.
    Answer {
        /// The bounded answer text.
        text: String,
    },
    /// Provider-supplied reasoning, kept separate from answer content.
    Reasoning {
        /// The bounded reasoning text.
        text: String,
    },
}

impl ExternalAgentRecord {
    /// Maps the record into the common journal event stream.
    ///
    /// The result is a plain journal event carrying untrusted text; the runtime
    /// does not read tool authority from it.
    pub fn into_event(self) -> Event {
        match self {
            Self::Answer { text } => Event::Text(text),
            Self::Reasoning { text } => Event::Reasoning(text),
        }
    }
}

/// The reason one external-agent output frame was refused.
///
/// The distinction is honest evidence rather than cosmetics: a frame that is
/// merely malformed carries no claim, while a frame that names tool or effect
/// authority is an active attempt to gain authority the external agent does not
/// have. Both are refused and neither ever becomes an event.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExternalAgentRefusal {
    /// The frame exceeded the adapter's byte bound.
    Oversized,
    /// The frame was not a bounded JSON object, or named no `type`.
    Malformed,
    /// The frame was structurally sound but named an unsupported output type,
    /// including one claiming tool or effect authority.
    Unsupported {
        /// The peer-supplied type label, untrusted and unbounded in meaning.
        kind: String,
    },
}

/// A bounded structured-output adapter for one external-agent backend.
///
/// The adapter decodes a single bounded record frame into an
/// [`ExternalAgentRecord`]. It exists because some external agents can emit
/// structured output; it deliberately refuses every other frame, including a
/// frame that names a tool call, so an external agent can never inject native
/// tool intent through its output.
///
/// ```rust
/// use sav::runtime::{ExternalAgentAdapter, ExternalAgentRefusal};
///
/// let adapter = ExternalAgentAdapter::bounded(1024).unwrap();
/// let record = adapter.decode(r#"{"type":"answer","text":"done"}"#).unwrap();
/// assert_eq!(
///     record,
///     sav::runtime::ExternalAgentRecord::Answer { text: "done".into() }
/// );
/// // A frame claiming tool authority is refused, not translated.
/// assert_eq!(
///     adapter.decode(r#"{"type":"tool_call","name":"write_file","text":"x"}"#),
///     Err(ExternalAgentRefusal::Unsupported {
///         kind: "tool_call".into()
///     })
/// );
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExternalAgentAdapter {
    max_record_bytes: usize,
}

impl ExternalAgentAdapter {
    /// Creates an adapter bound to `max_record_bytes` per decoded frame.
    ///
    /// The bound must be positive and no larger than
    /// [`MAX_EXTENSION_PAYLOAD_BYTES`](super::MAX_EXTENSION_PAYLOAD_BYTES).
    pub fn bounded(max_record_bytes: usize) -> Option<Self> {
        if max_record_bytes == 0 || max_record_bytes > super::MAX_EXTENSION_PAYLOAD_BYTES {
            return None;
        }
        Some(Self { max_record_bytes })
    }

    /// The accepted per-frame bound.
    pub const fn max_record_bytes(&self) -> usize {
        self.max_record_bytes
    }

    /// Decodes one bounded structured-output frame.
    ///
    /// An oversized frame, malformed JSON, an unknown or blank `type`, and any
    /// frame that claims tool authority or effect authority are refusals. A
    /// refusal never becomes an event, so a refused frame has no effect.
    pub fn decode(&self, frame: &str) -> Result<ExternalAgentRecord, ExternalAgentRefusal> {
        if frame.len() > self.max_record_bytes {
            return Err(ExternalAgentRefusal::Oversized);
        }
        let value: serde_json::Value =
            serde_json::from_str(frame).map_err(|_| ExternalAgentRefusal::Malformed)?;
        let object = value.as_object().ok_or(ExternalAgentRefusal::Malformed)?;
        let kind = object
            .get("type")
            .and_then(serde_json::Value::as_str)
            .ok_or(ExternalAgentRefusal::Malformed)?;
        let text = object
            .get("text")
            .and_then(serde_json::Value::as_str)
            .ok_or(ExternalAgentRefusal::Malformed)?;
        match kind {
            "answer" => Ok(ExternalAgentRecord::Answer {
                text: text.to_owned(),
            }),
            "reasoning" => Ok(ExternalAgentRecord::Reasoning {
                text: text.to_owned(),
            }),
            _ => Err(ExternalAgentRefusal::Unsupported {
                kind: kind.to_owned(),
            }),
        }
    }

    /// The bounded diagnostic for one of this adapter's refusals, safe to record.
    ///
    /// The peer-supplied type label is echoed only inside a short bound and is
    /// never interpreted; recording a refusal keeps an authority claim
    /// inspectable without granting it anything.
    pub fn describe_refusal(&self, refusal: &ExternalAgentRefusal) -> String {
        match refusal {
            ExternalAgentRefusal::Oversized => format!(
                "the external-agent output frame exceeds the accepted bound of {} bytes",
                self.max_record_bytes
            ),
            ExternalAgentRefusal::Malformed => {
                "the external-agent output frame is not a bounded JSON object with a `type` \
                 and `text`"
                    .to_owned()
            }
            ExternalAgentRefusal::Unsupported { kind } => format!(
                "the external-agent output type `{}` is unsupported; external-agent output \
                 never carries tool or effect authority",
                kind.chars().take(128).collect::<String>()
            ),
        }
    }
}

/// Captures the bounded artifact paths present in the run's workspace.
///
/// Only regular files are recorded, in a deterministic order, and at most
/// [`MAX_ARTIFACT_PATHS`] of them. Directory entries are inspected without
/// traversing symlinks, so a link or special file is skipped rather than
/// followed: the capture never escapes the workspace and never records a target
/// it did not see itself. The capture records what is there; it promotes nothing
/// and grants no authority.
///
/// ```rust
/// use sav::runtime::capture_artifacts;
///
/// // A missing workspace is a refusal, not an empty capture.
/// assert!(capture_artifacts(std::path::Path::new("/nonexistent/kvist")).is_err());
/// ```
pub fn capture_artifacts(workspace: &std::path::Path) -> Result<Vec<String>, String> {
    if !workspace.is_dir() {
        return Err(format!(
            "the external-agent workspace `{}` is not a directory",
            workspace.display()
        ));
    }
    let mut artifacts = Vec::new();
    let mut entries = std::fs::read_dir(workspace)
        .map_err(|source| format!("cannot inspect the external-agent workspace: {source}"))?;
    loop {
        let Some(entry) = entries
            .next()
            .transpose()
            .map_err(|source| format!("cannot inspect the external-agent workspace: {source}"))?
        else {
            break;
        };
        let metadata = entry
            .metadata()
            .map_err(|source| format!("cannot inspect an external-agent artifact: {source}"))?;
        if !metadata.is_file() {
            continue;
        }
        if artifacts.len() == MAX_ARTIFACT_PATHS {
            break;
        }
        artifacts.push(entry.path().to_string_lossy().into_owned());
    }
    artifacts.sort();
    Ok(artifacts)
}

/// Bounds one captured VCS diff for the launch evidence.
///
/// A blank diff is absent rather than an empty claim, and an oversized diff is
/// refused rather than truncated into a misleading record.
pub fn capture_vcs_diff(diff: &str) -> Result<Option<String>, String> {
    if diff.trim().is_empty() {
        return Ok(None);
    }
    if diff.len() > MAX_ARTIFACT_EVIDENCE_BYTES {
        return Err(format!(
            "the external-agent VCS diff exceeds the accepted bound of \
             {MAX_ARTIFACT_EVIDENCE_BYTES} bytes"
        ));
    }
    Ok(Some(diff.to_owned()))
}

/// Bounded launch evidence for one external-agent run.
///
/// The evidence records the exact executable, version, arguments, advertised
/// tier, workspace, credential and network exclusion state, and the bounded
/// artifacts and VCS diff. It is pure data: it carries no executable
/// implementation, no credential, and no resource grant.
///
/// ```rust
/// use sav::runtime::{ExternalAgentTier, LaunchEvidence};
///
/// let evidence = LaunchEvidence {
///     executable: "/usr/bin/copilot".into(),
///     version: Some("1.0".into()),
///     arguments: vec!["--prompt".into(), "hello".into()],
///     tier: ExternalAgentTier::Sandboxed,
///     policy: "kvist-external-sandboxed".into(),
///     workspace: "/workspace".into(),
///     credentials_excluded: true,
///     network_excluded: true,
///     capabilities: None,
///     artifacts: vec!["/workspace/note.txt".into()],
///     vcs_diff: None,
/// };
/// assert_eq!(evidence.tier, ExternalAgentTier::Sandboxed);
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LaunchEvidence {
    /// The exact executable path.
    pub executable: String,
    /// The executable's version string, if available.
    pub version: Option<String>,
    /// The exact arguments.
    pub arguments: Vec<String>,
    /// The advertised assurance tier.
    pub tier: ExternalAgentTier,
    /// The explicitly stated execution policy for this run.
    pub policy: String,
    /// The workspace directory.
    pub workspace: String,
    /// Whether credentials are excluded.
    pub credentials_excluded: bool,
    /// Whether network access is excluded.
    pub network_excluded: bool,
    /// The verified backend capabilities that established the
    /// exclusions above, when a probe confirmed them. `None` when
    /// the run is host-acknowledged and no backend probe ran.
    pub capabilities: Option<Capabilities>,
    /// The bounded artifacts (file paths or digests).
    pub artifacts: Vec<String>,
    /// The bounded VCS diff, if available.
    pub vcs_diff: Option<String>,
}

/// A fail-closed external-agent launch that checks the tier's requirements
/// against verified backend capabilities and returns bounded launch evidence.
///
/// Exclusions are never taken on the caller's word: a [`Capabilities`]
/// probe result is required, and the tier's requirements are checked
/// against what the probe actually confirmed (complete namespace and
/// session mediation for the [`ExternalAgentTier::Sandboxed`] tier;
/// network and user/mount namespaces for credential and network
/// exclusion). A launch with no probe, or a probe that does not
/// confirm a required capability, fails closed. Host-acknowledged
/// runs, which have no sandbox, still require a probe confirming
/// the exclusions they claim. Cancellation is checked before the
/// capability checks, so a cancelled run never reaches them.
///
/// ```rust
/// use sav::runtime::{Capabilities, ExternalAgentLaunch, ExternalAgentTier, Namespaces};
/// use sav::CancellationToken;
///
/// // A sandboxed tier without a confirmed probe fails closed.
/// let launch = ExternalAgentLaunch::new(
///     ExternalAgentTier::Sandboxed,
///     "/usr/bin/copilot".into(),
///     None,
///     Vec::new(),
///     "/workspace".into(),
///     None,
///     Vec::new(),
///     None,
/// );
/// assert!(launch.launch(&CancellationToken::new()).is_err());
///
/// // A complete probe confirms the sandboxed tier.
/// let complete = Capabilities {
///     namespaces: Namespaces {
///         mount: true, network: true, pid: true, ipc: true, uts: true, user: true,
///     },
///     new_session: true,
///     parent_death_signal: true,
/// };
/// let launch = ExternalAgentLaunch::new(
///     ExternalAgentTier::Sandboxed,
///     "/usr/bin/copilot".into(),
///     None,
///     Vec::new(),
///     "/workspace".into(),
///     Some(complete),
///     Vec::new(),
///     None,
/// );
/// assert!(launch.launch(&CancellationToken::new()).is_ok());
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExternalAgentLaunch {
    tier: ExternalAgentTier,
    executable: String,
    version: Option<String>,
    arguments: Vec<String>,
    policy: String,
    workspace: String,
    capabilities: Option<Capabilities>,
    artifacts: Vec<String>,
    vcs_diff: Option<String>,
}

impl ExternalAgentLaunch {
    /// Creates a new launch with the given tier, executable, version,
    /// arguments, workspace, verified backend capabilities (from a
    /// runner probe; `None` when no probe ran), artifacts, and VCS
    /// diff.
    ///
    /// The policy defaults to the conservative [`ExternalAgentTier`]
    /// policy name. A host with a separately authorized policy uses
    /// [`ExternalAgentLaunch::with_policy`] so the evidence records
    /// the exact policy that was approved, never an implied
    /// auto-approval.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tier: ExternalAgentTier,
        executable: String,
        version: Option<String>,
        arguments: Vec<String>,
        workspace: String,
        capabilities: Option<Capabilities>,
        artifacts: Vec<String>,
        vcs_diff: Option<String>,
    ) -> Self {
        Self {
            tier,
            executable,
            version,
            arguments,
            policy: tier.default_policy().to_owned(),
            workspace,
            capabilities,
            artifacts,
            vcs_diff,
        }
    }

    /// Sets the explicitly stated execution policy recorded in the evidence.
    ///
    /// A blank policy is rejected rather than defaulted: an external-agent run
    /// must record the policy it actually ran under, and there is no
    /// auto-approval default that could stand in for one.
    pub fn with_policy(mut self, policy: impl AsRef<str>) -> Result<Self, String> {
        self.policy = bounded_label(policy.as_ref(), "execution policy")?;
        Ok(self)
    }

    /// Checks the tier's requirements against the verified backend
    /// capabilities and returns bounded launch evidence, or fails
    /// closed.
    ///
    /// Cancellation is checked first: a cancelled run never reaches
    /// the capability checks. Then the tier's requirements are
    /// checked against the probe: a [`ExternalAgentTier::Sandboxed`]
    /// tier needs a complete probe (whole-process mediation);
    /// every tier needs a probe confirming credential and network
    /// exclusion. A missing probe is a refusal, not an attestation.
    pub fn launch(&self, cancellation: &CancellationToken) -> Result<LaunchEvidence, String> {
        if cancellation.is_cancelled() {
            return Err("the external-agent run was cancelled before launch".to_owned());
        }
        let Some(capabilities) = self.capabilities else {
            return Err(format!(
                "the selected tier {:?} requires a verified backend capability probe, \
                 but no probe result was supplied; no unconstrained host execution is substituted",
                self.tier
            ));
        };
        if self.tier.requires_sandbox() && !capabilities.complete() {
            return Err(format!(
                "the selected tier {:?} requires a sandbox, but the verified backend \
                 capabilities do not confirm whole-process sandboxing",
                self.tier
            ));
        }
        if self.tier.requires_credential_exclusion()
            && !capabilities.enforces_credential_exclusion()
        {
            return Err(format!(
                "the selected tier {:?} requires credential exclusion, \
                 but the verified backend capabilities do not confirm it",
                self.tier
            ));
        }
        if self.tier.requires_network_exclusion() && !capabilities.enforces_network_exclusion() {
            return Err(format!(
                "the selected tier {:?} requires network exclusion, \
                 but the verified backend capabilities do not confirm it",
                self.tier
            ));
        }
        Ok(LaunchEvidence {
            executable: self.executable.clone(),
            version: self.version.clone(),
            arguments: self.arguments.clone(),
            tier: self.tier,
            policy: self.policy.clone(),
            workspace: self.workspace.clone(),
            credentials_excluded: true,
            network_excluded: true,
            capabilities: Some(capabilities),
            artifacts: self.artifacts.clone(),
            vcs_diff: self.vcs_diff.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tier_advertises_coarse_grained_classification() {
        assert!(ExternalAgentTier::Sandboxed.requires_sandbox());
        assert!(!ExternalAgentTier::HostAcknowledged.requires_sandbox());
        assert!(ExternalAgentTier::Sandboxed.requires_credential_exclusion());
        assert!(ExternalAgentTier::HostAcknowledged.requires_credential_exclusion());
        assert!(ExternalAgentTier::Sandboxed.requires_network_exclusion());
        assert!(ExternalAgentTier::HostAcknowledged.requires_network_exclusion());
    }

    #[test]
    fn sandboxed_tier_fails_closed_without_a_probe() {
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::Sandboxed,
            "/usr/bin/copilot".to_owned(),
            Some("1.0".to_owned()),
            vec!["--prompt".to_owned(), "hello".to_owned()],
            "/workspace".to_owned(),
            None,
            Vec::new(),
            None,
        );
        let error = launch.launch(&CancellationToken::new()).unwrap_err();
        assert!(error.contains("requires a verified backend capability probe"));
    }

    #[test]
    fn sandboxed_tier_fails_closed_without_complete_mediation() {
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::Sandboxed,
            "/usr/bin/copilot".to_owned(),
            Some("1.0".to_owned()),
            vec!["--prompt".to_owned(), "hello".to_owned()],
            "/workspace".to_owned(),
            Some(exclusion_capabilities()),
            Vec::new(),
            None,
        );
        let error = launch.launch(&CancellationToken::new()).unwrap_err();
        assert!(error.contains("requires a sandbox"));
    }

    #[test]
    fn host_acknowledged_tier_succeeds_with_a_confirmed_probe() {
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::HostAcknowledged,
            "/usr/bin/copilot".to_owned(),
            Some("1.0".to_owned()),
            vec!["--prompt".to_owned(), "hello".to_owned()],
            "/workspace".to_owned(),
            Some(exclusion_capabilities()),
            Vec::new(),
            None,
        );
        let evidence = launch.launch(&CancellationToken::new()).unwrap();
        assert_eq!(evidence.tier, ExternalAgentTier::HostAcknowledged);
        assert_eq!(evidence.executable, "/usr/bin/copilot");
        assert_eq!(evidence.version.as_deref(), Some("1.0"));
        assert_eq!(evidence.arguments, vec!["--prompt", "hello"]);
        assert_eq!(evidence.workspace, "/workspace");
        assert!(evidence.credentials_excluded);
        assert!(evidence.network_excluded);
    }

    #[test]
    fn credential_exclusion_is_mandatory() {
        let mut capabilities = exclusion_capabilities();
        capabilities.namespaces.user = false;
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::HostAcknowledged,
            "/usr/bin/copilot".to_owned(),
            None,
            Vec::new(),
            "/workspace".to_owned(),
            Some(capabilities),
            Vec::new(),
            None,
        );
        let error = launch.launch(&CancellationToken::new()).unwrap_err();
        assert!(error.contains("credential exclusion"));
    }

    #[test]
    fn network_exclusion_is_mandatory() {
        let mut capabilities = exclusion_capabilities();
        capabilities.namespaces.network = false;
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::HostAcknowledged,
            "/usr/bin/copilot".to_owned(),
            None,
            Vec::new(),
            "/workspace".to_owned(),
            Some(capabilities),
            Vec::new(),
            None,
        );
        let error = launch.launch(&CancellationToken::new()).unwrap_err();
        assert!(error.contains("network exclusion"));
    }

    #[test]
    fn cancellation_fails_before_capability_checks() {
        let cancellation = CancellationToken::new();
        cancellation.cancel();
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::Sandboxed,
            "/usr/bin/copilot".to_owned(),
            None,
            Vec::new(),
            "/workspace".to_owned(),
            None,
            Vec::new(),
            None,
        );
        let error = launch.launch(&cancellation).unwrap_err();
        assert!(error.contains("cancelled"));
    }

    #[test]
    fn host_acknowledged_policy_is_its_own_baseline_and_grants_nothing() {
        assert_eq!(
            ExternalAgentTier::HostAcknowledged.default_policy(),
            "kvist-external-host-acknowledged"
        );
        assert_eq!(
            ExternalAgentTier::Sandboxed.default_policy(),
            "kvist-external-sandboxed"
        );
        // The two tiers never share a policy name, so evidence cannot confuse
        // a host-acknowledged run with a sandboxed one.
        assert_ne!(
            ExternalAgentTier::HostAcknowledged.default_policy(),
            ExternalAgentTier::Sandboxed.default_policy()
        );
    }

    #[test]
    fn launch_evidence_records_artifacts_and_vcs_diff() {
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::Sandboxed,
            "/usr/bin/copilot".to_owned(),
            Some("1.0".to_owned()),
            vec!["--prompt".to_owned(), "hello".to_owned()],
            "/workspace".to_owned(),
            Some(complete_capabilities()),
            vec!["/workspace/note.txt".to_owned()],
            Some("diff --git a/note.txt b/note.txt".to_owned()),
        );
        let evidence = launch.launch(&CancellationToken::new()).unwrap();
        assert_eq!(evidence.artifacts, vec!["/workspace/note.txt"]);
        assert_eq!(
            evidence.vcs_diff.as_deref(),
            Some("diff --git a/note.txt b/note.txt")
        );
    }

    /// A capability set confirming credential and network exclusion
    /// but not whole-process mediation.
    fn exclusion_capabilities() -> Capabilities {
        Capabilities {
            namespaces: super::super::execution_backend::Namespaces {
                mount: true,
                network: true,
                pid: false,
                ipc: false,
                uts: false,
                user: true,
            },
            new_session: false,
            parent_death_signal: false,
        }
    }

    /// A capability set that confirms whole-process sandboxing.
    fn complete_capabilities() -> Capabilities {
        Capabilities {
            namespaces: super::super::execution_backend::Namespaces {
                mount: true,
                network: true,
                pid: true,
                ipc: true,
                uts: true,
                user: true,
            },
            new_session: true,
            parent_death_signal: true,
        }
    }

    fn sandboxed_profile() -> ExternalAgentProfile {
        ExternalAgentProfile::new(
            "copilot",
            "/usr/bin/copilot",
            Some("1.0"),
            vec!["--prompt".to_owned()],
            "/workspace",
            ExternalAgentTier::Sandboxed,
            "kvist-external-sandboxed",
        )
        .expect("valid profile")
    }

    #[test]
    fn profile_always_classifies_as_opaque_external_agent() {
        let profile = sandboxed_profile();
        // External agents are never a native transport and never mediated.
        assert_eq!(profile.class(), BackendClass::ExternalAgent);
        assert!(!profile.class().mediates_tool_intents());
        assert_eq!(profile.tier(), ExternalAgentTier::Sandboxed);
        // The classification round-trips through its wire form unchanged.
        let wire = serde_json::to_string(&profile.class()).unwrap();
        assert_eq!(wire, "\"external_agent\"");
    }

    #[test]
    fn profile_requires_an_explicit_name_executable_and_policy() {
        // There is no auto-approval default that could stand in for a policy.
        assert!(
            ExternalAgentProfile::new(
                "copilot",
                "/usr/bin/copilot",
                None::<&str>,
                Vec::new(),
                "/workspace",
                ExternalAgentTier::Sandboxed,
                "   ",
            )
            .is_err()
        );
        // A blank executable or workspace is refused, not silently defaulted.
        assert!(
            ExternalAgentProfile::new(
                "copilot",
                "",
                None::<&str>,
                Vec::new(),
                "/workspace",
                ExternalAgentTier::Sandboxed,
                "policy",
            )
            .is_err()
        );
        // An argument beyond the rendered-command byte bound is refused, and a
        // control character in an argument is refused rather than passed through.
        assert!(
            ExternalAgentProfile::new(
                "copilot",
                "/usr/bin/copilot",
                None::<&str>,
                vec!["a".repeat(MAX_COMMAND_ARGUMENT_BYTES + 1)],
                "/workspace",
                ExternalAgentTier::Sandboxed,
                "policy",
            )
            .is_err()
        );
        assert!(
            ExternalAgentProfile::new(
                "copilot",
                "/usr/bin/copilot",
                None::<&str>,
                vec!["a\0b".to_owned()],
                "/workspace",
                ExternalAgentTier::Sandboxed,
                "policy",
            )
            .is_err()
        );
        // The argv entry count is bounded too.
        assert!(
            ExternalAgentProfile::new(
                "copilot",
                "/usr/bin/copilot",
                None::<&str>,
                vec!["a".to_owned(); MAX_COMMAND_ARGUMENTS + 1],
                "/workspace",
                ExternalAgentTier::Sandboxed,
                "policy",
            )
            .is_err()
        );
        assert_eq!(sandboxed_profile().name(), "copilot");
    }

    #[test]
    fn profile_refuses_a_tier_that_cannot_enforce_its_policy() {
        let profile = sandboxed_profile();
        // No probe at all: the backend cannot confirm whole-process sandboxing.
        let error = profile.admit(None).unwrap_err();
        assert!(error.contains("whole-process sandboxing"));
        assert!(error.contains("no unconstrained host execution"));

        // A partial probe is not a sandbox either.
        let mut partial = complete_capabilities();
        partial.namespaces.user = false;
        assert!(profile.admit(Some(partial)).is_err());
        let mut no_session = complete_capabilities();
        no_session.new_session = false;
        assert!(profile.admit(Some(no_session)).is_err());

        // With the required capabilities the profile admits the run.
        let launch = profile.admit(Some(complete_capabilities())).unwrap();
        let evidence = launch.launch(&CancellationToken::new()).unwrap();
        assert_eq!(evidence.tier, ExternalAgentTier::Sandboxed);
        assert_eq!(evidence.executable, "/usr/bin/copilot");
        assert_eq!(evidence.version.as_deref(), Some("1.0"));
        assert_eq!(evidence.arguments, vec!["--prompt"]);
        assert_eq!(evidence.workspace, "/workspace");
        // The evidence records the explicitly stated policy, not a default.
        assert_eq!(evidence.policy, "kvist-external-sandboxed");
    }

    #[test]
    fn profile_refuses_without_credential_or_network_exclusion() {
        // A host-acknowledged profile isolates the exclusion checks
        // from the whole-process mediation check.
        let profile = ExternalAgentProfile::new(
            "gemini",
            "/usr/bin/gemini",
            None::<&str>,
            Vec::new(),
            "/workspace",
            ExternalAgentTier::HostAcknowledged,
            "kvist-external-host-acknowledged",
        )
        .unwrap();
        let mut no_user = exclusion_capabilities();
        no_user.namespaces.user = false;
        let error = profile.admit(Some(no_user)).unwrap_err();
        assert!(error.contains("credential exclusion"));
        let mut no_network = exclusion_capabilities();
        no_network.namespaces.network = false;
        let error = profile.admit(Some(no_network)).unwrap_err();
        assert!(error.contains("network exclusion"));
    }

    #[test]
    fn host_acknowledged_profile_needs_no_sandbox_but_stays_classified() {
        let profile = ExternalAgentProfile::new(
            "gemini",
            "/usr/bin/gemini",
            None::<&str>,
            Vec::new(),
            "/workspace",
            ExternalAgentTier::HostAcknowledged,
            "kvist-external-host-acknowledged",
        )
        .unwrap();
        // The host-acknowledged tier needs no sandbox, but it still
        // requires a probe confirming the exclusions it claims.
        assert!(profile.admit(None).is_err());
        let evidence = profile
            .admit(Some(exclusion_capabilities()))
            .unwrap()
            .launch(&CancellationToken::new())
            .unwrap();
        assert_eq!(evidence.tier, ExternalAgentTier::HostAcknowledged);
        assert!(evidence.credentials_excluded);
        assert!(evidence.network_excluded);
        assert_eq!(profile.class(), BackendClass::ExternalAgent);
    }

    #[test]
    fn policy_must_be_stated_explicitly_or_defaults_to_the_tier_baseline() {
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::Sandboxed,
            "/usr/bin/copilot".to_owned(),
            None,
            Vec::new(),
            "/workspace".to_owned(),
            Some(complete_capabilities()),
            Vec::new(),
            None,
        );
        // The baseline names the tier's restrictions; it is not an approval.
        assert_eq!(
            launch.launch(&CancellationToken::new()).unwrap().policy,
            "kvist-external-sandboxed"
        );
        // A separately authorized policy is recorded exactly.
        let authorized = launch
            .clone()
            .with_policy("kvist-external-authorized-2026")
            .unwrap();
        assert_eq!(
            authorized.launch(&CancellationToken::new()).unwrap().policy,
            "kvist-external-authorized-2026"
        );
        // A blank policy is refused rather than defaulted.
        assert!(launch.clone().with_policy("  ").is_err());
    }

    #[test]
    fn adapter_admits_structured_output_but_never_tool_authority() {
        let adapter = ExternalAgentAdapter::bounded(1024).expect("bounded adapter");
        let answer = adapter
            .decode(r#"{"type":"answer","text":"done"}"#)
            .unwrap();
        assert_eq!(
            answer,
            ExternalAgentRecord::Answer {
                text: "done".into()
            }
        );
        let reasoning = adapter
            .decode(r#"{"type":"reasoning","text":"thinking"}"#)
            .unwrap();
        assert_eq!(
            reasoning,
            ExternalAgentRecord::Reasoning {
                text: "thinking".into()
            }
        );
        // Mapped output is a plain journal event, not a tool intent.
        assert!(matches!(answer.into_event(), Event::Text(_)));

        // A frame claiming tool or effect authority is refused, not translated,
        // and the refusal names the attempted type so it stays inspectable.
        assert_eq!(
            adapter.decode(r#"{"type":"tool_call","name":"write_file","text":"x"}"#),
            Err(ExternalAgentRefusal::Unsupported {
                kind: "tool_call".into()
            })
        );
        assert_eq!(
            adapter.decode(r#"{"type":"tool_use","text":"x"}"#),
            Err(ExternalAgentRefusal::Unsupported {
                kind: "tool_use".into()
            })
        );
        // Malformed frames are refused distinctly from an authority claim.
        assert_eq!(
            adapter.decode("not json"),
            Err(ExternalAgentRefusal::Malformed)
        );
        assert_eq!(
            adapter.decode("[1,2]"),
            Err(ExternalAgentRefusal::Malformed)
        );
        assert_eq!(
            adapter.decode(r#"{"text":"x"}"#),
            Err(ExternalAgentRefusal::Malformed)
        );
        // An oversized frame is refused before it is parsed.
        let oversized = "x".repeat(1025);
        assert_eq!(
            adapter.decode(&oversized),
            Err(ExternalAgentRefusal::Oversized)
        );
        assert!(
            adapter
                .describe_refusal(&ExternalAgentRefusal::Oversized)
                .contains("1024 bytes")
        );
        assert!(
            adapter
                .describe_refusal(&ExternalAgentRefusal::Unsupported {
                    kind: "tool_call".into()
                })
                .contains("never carries tool or effect authority")
        );
        // The bound is positive and no larger than the payload ceiling.
        assert!(ExternalAgentAdapter::bounded(0).is_none());
        assert!(
            ExternalAgentAdapter::bounded(super::super::MAX_EXTENSION_PAYLOAD_BYTES + 1).is_none()
        );
        assert_eq!(adapter.max_record_bytes(), 1024);
    }

    #[test]
    fn artifact_capture_is_bounded_and_skips_links_and_special_files() {
        let workspace = tempfile::tempdir().unwrap();
        let root = workspace.path();
        std::fs::write(root.join("b.txt"), b"b").unwrap();
        std::fs::write(root.join("a.txt"), b"a").unwrap();
        std::fs::create_dir(root.join("sub")).unwrap();
        std::os::unix::fs::symlink(root.join("a.txt"), root.join("link.txt")).unwrap();

        let artifacts = capture_artifacts(root).unwrap();
        // Regular files only, in a deterministic order; the link and the
        // directory are skipped rather than followed.
        assert_eq!(
            artifacts,
            vec![
                root.join("a.txt").to_string_lossy().into_owned(),
                root.join("b.txt").to_string_lossy().into_owned(),
            ]
        );

        // A missing workspace is refused rather than reported as empty.
        assert!(capture_artifacts(&root.join("absent")).is_err());

        // The path count is bounded.
        let bounded = tempfile::tempdir().unwrap();
        for index in 0..MAX_ARTIFACT_PATHS + 5 {
            std::fs::write(bounded.path().join(format!("{index:04}.txt")), b"x").unwrap();
        }
        assert_eq!(
            capture_artifacts(bounded.path()).unwrap().len(),
            MAX_ARTIFACT_PATHS
        );
    }

    #[test]
    fn vcs_diff_capture_is_bounded_and_records_absence_honestly() {
        // A blank diff is absent rather than an empty claim.
        assert_eq!(capture_vcs_diff("").unwrap(), None);
        assert_eq!(capture_vcs_diff("   \n").unwrap(), None);
        // A real diff is recorded exactly.
        assert_eq!(
            capture_vcs_diff("diff --git a/a b/a").unwrap().as_deref(),
            Some("diff --git a/a b/a")
        );
        // An oversized diff is refused rather than truncated into a
        // misleading record.
        assert!(capture_vcs_diff(&"x".repeat(MAX_ARTIFACT_EVIDENCE_BYTES + 1)).is_err());
    }

    #[test]
    fn evidence_records_the_capture_it_was_given() {
        let workspace = tempfile::tempdir().unwrap();
        std::fs::write(workspace.path().join("note.txt"), b"note").unwrap();
        let diff = capture_vcs_diff("diff --git a/note.txt b/note.txt").unwrap();
        let artifacts = capture_artifacts(workspace.path()).unwrap();

        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::Sandboxed,
            "/usr/bin/copilot".to_owned(),
            Some("1.0".to_owned()),
            vec!["--prompt".to_owned()],
            workspace.path().to_string_lossy().into_owned(),
            Some(complete_capabilities()),
            artifacts,
            diff,
        );
        let evidence = launch.launch(&CancellationToken::new()).unwrap();
        assert_eq!(
            evidence.artifacts,
            vec![
                workspace
                    .path()
                    .join("note.txt")
                    .to_string_lossy()
                    .into_owned()
            ]
        );
        assert_eq!(
            evidence.vcs_diff.as_deref(),
            Some("diff --git a/note.txt b/note.txt")
        );
        // The evidence is pure data: it carries no environment or credential
        // field, so serialization cannot leak one.
        let recorded: serde_json::Value =
            serde_json::to_value(&evidence).expect("serializable evidence");
        assert!(recorded.get("environment").is_none());
        assert!(recorded.get("credentials").is_none());
        assert!(
            serde_json::to_string(&evidence)
                .expect("evidence JSON")
                .contains("kvist-external-sandboxed")
        );
    }
}
