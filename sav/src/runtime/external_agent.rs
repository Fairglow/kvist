//! Explicit external-agent classification, capability checks, and launch evidence.
//!
//! Every external-agent run advertises a coarse-grained assurance tier, fails
//! closed when the selected tier cannot enforce its required policy, and records
//! bounded launch evidence (exact executable, version, arguments, policy,
//! workspace, and artifacts). The module owns no effect authority: the host
//! still decides whether to launch the process.

use serde::Serialize;

use crate::CancellationToken;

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
///     workspace: "/workspace".into(),
///     credentials_excluded: true,
///     network_excluded: true,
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
    /// The workspace directory.
    pub workspace: String,
    /// Whether credentials are excluded.
    pub credentials_excluded: bool,
    /// Whether network access is excluded.
    pub network_excluded: bool,
    /// The bounded artifacts (file paths or digests).
    pub artifacts: Vec<String>,
    /// The bounded VCS diff, if available.
    pub vcs_diff: Option<String>,
}

/// A fail-closed external-agent launch that checks the tier's requirements
/// against the available capabilities and returns bounded launch evidence.
///
/// The launch fails closed when the selected tier cannot enforce its required
/// policy: a [`ExternalAgentTier::Sandboxed`] tier without a sandbox, or any
/// tier without credential or network exclusion. Cancellation is checked before
/// the capability checks, so a cancelled run never reaches the capability
/// checks.
///
/// ```rust
/// use sav::runtime::{ExternalAgentLaunch, ExternalAgentTier};
/// use sav::CancellationToken;
///
/// // A sandboxed tier without a sandbox fails closed.
/// let launch = ExternalAgentLaunch::new(
///     ExternalAgentTier::Sandboxed,
///     "/usr/bin/copilot".into(),
///     None,
///     Vec::new(),
///     "/workspace".into(),
///     false, // no sandbox
///     true,
///     true,
///     Vec::new(),
///     None,
/// );
/// assert!(launch.launch(&CancellationToken::new()).is_err());
/// ```
pub struct ExternalAgentLaunch {
    tier: ExternalAgentTier,
    executable: String,
    version: Option<String>,
    arguments: Vec<String>,
    workspace: String,
    sandbox_available: bool,
    credentials_excluded: bool,
    network_excluded: bool,
    artifacts: Vec<String>,
    vcs_diff: Option<String>,
}

impl ExternalAgentLaunch {
    /// Creates a new launch with the given tier, executable, version, arguments,
    /// workspace, sandbox availability, credential and network exclusion state,
    /// artifacts, and VCS diff.
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        tier: ExternalAgentTier,
        executable: String,
        version: Option<String>,
        arguments: Vec<String>,
        workspace: String,
        sandbox_available: bool,
        credentials_excluded: bool,
        network_excluded: bool,
        artifacts: Vec<String>,
        vcs_diff: Option<String>,
    ) -> Self {
        Self {
            tier,
            executable,
            version,
            arguments,
            workspace,
            sandbox_available,
            credentials_excluded,
            network_excluded,
            artifacts,
            vcs_diff,
        }
    }

    /// Checks the tier's requirements against the available capabilities and
    /// returns bounded launch evidence, or fails closed.
    ///
    /// Cancellation is checked first: a cancelled run never reaches the
    /// capability checks. Then the tier's requirements are checked: a
    /// [`ExternalAgentTier::Sandboxed`] tier without a sandbox, or any tier
    /// without credential or network exclusion, is a refusal.
    pub fn launch(&self, cancellation: &CancellationToken) -> Result<LaunchEvidence, String> {
        if cancellation.is_cancelled() {
            return Err("the external-agent run was cancelled before launch".to_owned());
        }
        if self.tier.requires_sandbox() && !self.sandbox_available {
            return Err(format!(
                "the selected tier {:?} requires a sandbox, but no sandbox is available",
                self.tier
            ));
        }
        if self.tier.requires_credential_exclusion() && !self.credentials_excluded {
            return Err(format!(
                "the selected tier {:?} requires credential exclusion, \
                 but credentials are not excluded",
                self.tier
            ));
        }
        if self.tier.requires_network_exclusion() && !self.network_excluded {
            return Err(format!(
                "the selected tier {:?} requires network exclusion, \
                 but network is not excluded",
                self.tier
            ));
        }
        Ok(LaunchEvidence {
            executable: self.executable.clone(),
            version: self.version.clone(),
            arguments: self.arguments.clone(),
            tier: self.tier,
            workspace: self.workspace.clone(),
            credentials_excluded: self.credentials_excluded,
            network_excluded: self.network_excluded,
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
    fn sandboxed_tier_fails_closed_without_sandbox() {
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::Sandboxed,
            "/usr/bin/copilot".to_owned(),
            Some("1.0".to_owned()),
            vec!["--prompt".to_owned(), "hello".to_owned()],
            "/workspace".to_owned(),
            false,
            true,
            true,
            Vec::new(),
            None,
        );
        let error = launch.launch(&CancellationToken::new()).unwrap_err();
        assert!(error.contains("requires a sandbox"));
    }

    #[test]
    fn host_acknowledged_tier_succeeds_without_sandbox() {
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::HostAcknowledged,
            "/usr/bin/copilot".to_owned(),
            Some("1.0".to_owned()),
            vec!["--prompt".to_owned(), "hello".to_owned()],
            "/workspace".to_owned(),
            false,
            true,
            true,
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
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::HostAcknowledged,
            "/usr/bin/copilot".to_owned(),
            None,
            Vec::new(),
            "/workspace".to_owned(),
            false,
            false,
            true,
            Vec::new(),
            None,
        );
        let error = launch.launch(&CancellationToken::new()).unwrap_err();
        assert!(error.contains("credential exclusion"));
    }

    #[test]
    fn network_exclusion_is_mandatory() {
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::HostAcknowledged,
            "/usr/bin/copilot".to_owned(),
            None,
            Vec::new(),
            "/workspace".to_owned(),
            false,
            true,
            false,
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
            false,
            true,
            true,
            Vec::new(),
            None,
        );
        let error = launch.launch(&cancellation).unwrap_err();
        assert!(error.contains("cancelled"));
    }

    #[test]
    fn launch_evidence_records_artifacts_and_vcs_diff() {
        let launch = ExternalAgentLaunch::new(
            ExternalAgentTier::Sandboxed,
            "/usr/bin/copilot".to_owned(),
            Some("1.0".to_owned()),
            vec!["--prompt".to_owned(), "hello".to_owned()],
            "/workspace".to_owned(),
            true,
            true,
            true,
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
}
