//! Read-only artifact and accepted-intent validation reports.

use serde::Serialize;

use crate::project_state::{
    self, ComponentArtifactState, ComponentState, ProjectInspection, RevalidationCause,
};
use crate::vcs::VcsArtifactState;

/// One artifact's structural verdict and, for failures, the native diagnostic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationEntry {
    /// Path relative to the project root.
    pub path: String,
    /// `valid` or `issue`.
    pub state: &'static str,
    /// Exact validation failure, when detected.
    pub reason: Option<String>,
}

/// Validation of one component and its accepted intent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidatedComponent {
    /// Path relative to the configured component root.
    pub path: String,
    /// Aggregate state (which may also reflect queue progress).
    pub state: &'static str,
    /// Adjacent artifact results in requirements, contract, design, queue, record order.
    pub artifacts: Vec<ValidationEntry>,
    /// Invalid immediate-parent context, stale queue without recorded causes,
    /// or unresolved placeholders in the parent contract.
    pub intent_issues: Vec<String>,
    /// Accepted and observed revisions for changed intent documents.
    pub revalidation_causes: Vec<RevalidationCause>,
}

/// Structural, intent and tracking evidence for the selected scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ValidationReport {
    /// Whether no validation issue was found. This does not attest to unavailable tracking.
    pub valid: bool,
    /// Project artifact results not already listed under a component.
    pub root_artifacts: Vec<ValidationEntry>,
    /// Component results in discovery order.
    pub components: Vec<ValidatedComponent>,
    /// Detected durable-artifact tracking problems.
    pub vcs_issues: Vec<String>,
    /// Why tracking could not be verified, when applicable.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vcs_diagnostic: Option<String>,
    /// Project directory diagnostic, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root_diagnostic: Option<String>,
    /// Discovery failure, when present.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discovery_error: Option<String>,
}

impl ValidationReport {
    /// Whether validation found no issues in scope.
    pub fn is_valid(&self) -> bool {
        self.valid
    }

    /// Renders the complete report as compact JSON.
    pub fn to_json(&self) -> String {
        serde_json::json!(self).to_string()
    }
}

fn entry(path: String, reason: Option<String>) -> ValidationEntry {
    ValidationEntry {
        path,
        state: if reason.is_some() { "issue" } else { "valid" },
        reason,
    }
}

/// Reports validated artifacts and intent for an inspected project.
///
/// With `scoped`, the caller must have selected exactly one component in
/// `inspection.components`. Project prerequisites remain visible.
///
/// # Errors
///
/// Returns an error if an artifact's detailed diagnostic cannot be read.
pub fn validate(inspection: &ProjectInspection, scoped: bool) -> crate::Result<ValidationReport> {
    let root_artifacts: Vec<_> = project_state::project_artifacts(inspection, scoped)
        .map(|artifact| {
            entry(
                artifact.path.clone(),
                (!artifact.is_valid() || artifact.is_blocked()).then(|| artifact.status.clone()),
            )
        })
        .collect();
    let mut components = Vec::with_capacity(inspection.components.len());
    for component in &inspection.components {
        let directory = project_state::component_relative_dir(inspection, &component.path);
        let mut artifacts = Vec::with_capacity(component.artifacts.len());
        for artifact in &component.artifacts {
            let path = directory.join(artifact.path);
            let reason = match artifact.state {
                ComponentArtifactState::Valid => None,
                _ => Some(match path.to_str() {
                    Some(path) => {
                        project_state::inspect_recovery_artifact(&inspection.project_dir, path)?
                            .status
                    }
                    None => format!("{} (path is not valid UTF-8)", artifact.state.name()),
                }),
            };
            artifacts.push(entry(path.to_string_lossy().into_owned(), reason));
        }
        let mut intent_issues: Vec<_> = component.context_issue.iter().cloned().collect();
        if component.state == ComponentState::Stale && component.revalidation_causes.is_empty() {
            intent_issues.push("TODOS.yaml marks accepted intent stale".to_owned());
        }
        for path in &component.recovery_blockers {
            if !component
                .artifacts
                .iter()
                .any(|artifact| artifact.path == path)
            {
                intent_issues.push(format!("Unresolved recovery placeholders in {path}"));
            }
        }
        components.push(ValidatedComponent {
            path: component.path.to_string_lossy().into_owned(),
            state: component.state.name(),
            artifacts,
            intent_issues,
            revalidation_causes: component.revalidation_causes.clone(),
        });
    }
    let tracking_component = inspection.components.first().filter(|_| scoped);
    let vcs_issues: Vec<_> = project_state::tracking_artifacts(
        inspection,
        tracking_component.map(|component| component.path.as_path()),
    )
    .filter(|artifact| artifact.state != VcsArtifactState::Tracked)
    .map(|artifact| {
        format!(
            "{}: {}",
            artifact.path.display(),
            artifact.state.description()
        )
    })
    .collect();
    let valid = root_artifacts
        .iter()
        .all(|artifact| artifact.reason.is_none())
        && components.iter().all(|component| {
            component.intent_issues.is_empty()
                && component.revalidation_causes.is_empty()
                && component
                    .artifacts
                    .iter()
                    .all(|artifact| artifact.reason.is_none())
        })
        && vcs_issues.is_empty()
        && inspection.root_diagnostic.is_none()
        && inspection.discovery_error.is_none();
    Ok(ValidationReport {
        valid,
        root_artifacts,
        components,
        vcs_issues,
        vcs_diagnostic: inspection.vcs.diagnostic.clone(),
        root_diagnostic: inspection.root_diagnostic.clone(),
        discovery_error: inspection.discovery_error.clone(),
    })
}
