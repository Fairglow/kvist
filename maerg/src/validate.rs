//! Rigorous artifact validation: every root and component artifact is named
//! with its exact state, so `status` can stay focused on work that needs
//! attention while `validate` answers "is every artifact really valid?".

use std::fmt::Write;

use crate::project_state::{ComponentArtifactState, ComponentInspection, ProjectInspection};
use crate::vcs::{VcsArtifactState, VcsArtifactStatus};

/// The validation outcome of one artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValidationVerdict {
    /// The artifact is present, parseable, and matches its declared schema.
    Valid,
    /// The artifact needs attention for the reported reason.
    Issue,
}

impl ValidationVerdict {
    /// The stable lowercase name used by text and JSON reports.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Issue => "issue",
        }
    }
}

/// One validated artifact with the reason it needs attention, when it does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationEntry {
    /// Artifact path relative to the inspected project root.
    pub path: String,
    /// The validation verdict.
    pub verdict: ValidationVerdict,
    /// The recorded artifact status when the verdict is
    /// [`ValidationVerdict::Issue`].
    pub reason: Option<String>,
}

/// One component with the validation of each of its adjacent artifacts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidatedComponent {
    /// Component path relative to the configured component root.
    pub path: String,
    /// The aggregate component state name.
    pub state: &'static str,
    /// Validated adjacent artifacts in requirements, contract, design, queue,
    /// record order.
    pub artifacts: Vec<ValidationEntry>,
}

/// The complete validation result for one inspected project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationReport {
    /// Project-root artifacts (`kvist.toml` and the global intent documents)
    /// in stable order. Component artifacts are listed under their component.
    pub root_artifacts: Vec<ValidationEntry>,
    /// Component rows with their adjacent artifacts.
    pub components: Vec<ValidatedComponent>,
    /// Root-artifact diagnostics that apply to the whole project.
    pub root_diagnostic: Option<String>,
    /// Discovery failure, when component discovery could not complete.
    pub discovery_error: Option<String>,
    /// Durable-artifact tracking issues that need attention.
    pub vcs_issues: Vec<String>,
    /// Whether every validated artifact is valid.
    pub all_valid: bool,
}

impl ValidationReport {
    /// Whether every validated artifact is valid.
    pub fn is_valid(&self) -> bool {
        self.all_valid
    }

    /// Renders the canonical Markdown validation document.
    pub fn to_markdown(&self) -> String {
        let mut output = String::from("# Artifact Validation\n\n");
        let _ = writeln!(
            output,
            "**Result:** {}\n",
            if self.is_valid() {
                "all artifacts valid"
            } else {
                "issues found"
            }
        );
        let _ = writeln!(output, "## Root artifacts\n");
        let _ = writeln!(output, "| Artifact | State | Reason |");
        let _ = writeln!(output, "| --- | --- | --- |");
        for entry in &self.root_artifacts {
            let _ = writeln!(
                output,
                "| {} | {} | {} |",
                crate::presentation::literal(&entry.path),
                entry.verdict.name(),
                crate::presentation::literal(entry.reason.as_deref().unwrap_or(""))
            );
        }
        if let Some(diagnostic) = &self.root_diagnostic {
            let _ = writeln!(
                output,
                "\n**Diagnostic:** {}",
                crate::presentation::literal(diagnostic)
            );
        }
        if let Some(error) = &self.discovery_error {
            let _ = writeln!(
                output,
                "\n**Discovery error:** {}",
                crate::presentation::literal(error)
            );
        }
        if !self.vcs_issues.is_empty() {
            let _ = writeln!(output, "\n## Durable artifact tracking\n");
            for issue in &self.vcs_issues {
                let _ = writeln!(output, "- {}", crate::presentation::literal(issue));
            }
        }
        let _ = writeln!(output, "\n## Components\n");
        for component in &self.components {
            let _ = writeln!(
                output,
                "\n### Component: {}\n",
                crate::presentation::literal(&component.path)
            );
            let _ = writeln!(output, "**State:** {}\n", component.state);
            let _ = writeln!(output, "| Artifact | State | Reason |");
            let _ = writeln!(output, "| --- | --- | --- |");
            for entry in &component.artifacts {
                let _ = writeln!(
                    output,
                    "| {} | {} | {} |",
                    crate::presentation::literal(&entry.path),
                    entry.verdict.name(),
                    crate::presentation::literal(entry.reason.as_deref().unwrap_or(""))
                );
            }
        }
        if !self.is_valid() {
            let _ = write!(
                output,
                "\n**Next step:** review the issues above; `kvist doctor` inspects \
                 project health and `kvist repair --dry-run` previews recovery.\n"
            );
        }
        output
    }

    /// Renders the stable compact JSON validation report for automation.
    pub fn to_json(&self) -> String {
        let mut output = String::from("{\"valid\":");
        output.push_str(&self.all_valid.to_string());
        output.push_str(",\"root_artifacts\":[");
        let mut first = true;
        for entry in &self.root_artifacts {
            if !first {
                output.push(',');
            }
            first = false;
            write_entry_json(&mut output, entry);
        }
        output.push_str("],\"components\":[");
        for (index, component) in self.components.iter().enumerate() {
            if index > 0 {
                output.push(',');
            }
            output.push_str("{\"path\":");
            json_string(&mut output, &component.path);
            output.push_str(",\"state\":");
            json_string(&mut output, component.state);
            output.push_str(",\"artifacts\":[");
            for (index, entry) in component.artifacts.iter().enumerate() {
                if index > 0 {
                    output.push(',');
                }
                write_entry_json(&mut output, entry);
            }
            output.push_str("]}");
        }
        output.push_str("],\"vcs_issues\":[");
        for (index, issue) in self.vcs_issues.iter().enumerate() {
            if index > 0 {
                output.push(',');
            }
            json_string(&mut output, issue);
        }
        output.push(']');
        if let Some(diagnostic) = &self.root_diagnostic {
            output.push_str(",\"root_diagnostic\":");
            json_string(&mut output, diagnostic);
        }
        if let Some(error) = &self.discovery_error {
            output.push_str(",\"discovery_error\":");
            json_string(&mut output, error);
        }
        output.push('}');
        output
    }
}

fn write_entry_json(output: &mut String, entry: &ValidationEntry) {
    output.push_str("{\"path\":");
    json_string(output, &entry.path);
    output.push_str(",\"state\":");
    json_string(output, entry.verdict.name());
    output.push_str(",\"reason\":");
    match &entry.reason {
        Some(reason) => json_string(output, reason),
        None => output.push_str("null"),
    }
    output.push('}');
}

fn json_string(output: &mut String, value: &str) {
    output.push('"');
    for character in value.chars() {
        match character {
            '"' => output.push_str("\\\""),
            '\\' => output.push_str("\\\\"),
            '\n' => output.push_str("\\n"),
            '\r' => output.push_str("\\r"),
            '\t' => output.push_str("\\t"),
            '\u{08}' => output.push_str("\\b"),
            '\u{0c}' => output.push_str("\\f"),
            '\u{00}'..='\u{1f}' => {
                use std::fmt::Write;

                let _ = write!(output, "\\u{:04x}", character as u32);
            }
            _ => output.push(character),
        }
    }
    output.push('"');
}

/// Whether an inspected root artifact belongs to the project root itself
/// rather than to a component artifact listing.
fn is_project_root_artifact(path: &str) -> bool {
    matches!(
        path,
        "kvist.toml" | "VISION.md" | "ARCHITECTURE.md" | "ROOT_CONTRACT.md"
    )
}

/// Validates every root and component artifact of an inspected project.
pub fn validate(inspection: &ProjectInspection) -> ValidationReport {
    let root_artifacts: Vec<ValidationEntry> = inspection
        .artifacts
        .iter()
        .filter(|artifact| is_project_root_artifact(&artifact.path))
        .map(|artifact| {
            let valid = artifact.is_valid() && !artifact.is_blocked();
            ValidationEntry {
                path: artifact.path.clone(),
                verdict: if valid {
                    ValidationVerdict::Valid
                } else {
                    ValidationVerdict::Issue
                },
                reason: (!valid).then(|| artifact.status.clone()),
            }
        })
        .collect();
    let components: Vec<ValidatedComponent> = inspection
        .components
        .iter()
        .map(|component: &ComponentInspection| ValidatedComponent {
            path: component.path.to_string_lossy().into_owned(),
            state: component.state.name(),
            artifacts: component
                .artifacts
                .iter()
                .map(|artifact| ValidationEntry {
                    path: artifact.path.to_owned(),
                    verdict: match artifact.state {
                        ComponentArtifactState::Valid => ValidationVerdict::Valid,
                        _ => ValidationVerdict::Issue,
                    },
                    reason: (artifact.state != ComponentArtifactState::Valid)
                        .then(|| artifact.state.name().to_owned()),
                })
                .collect(),
        })
        .collect();
    let vcs_issues: Vec<String> = inspection
        .vcs
        .artifacts
        .iter()
        .filter(|artifact| artifact.state != VcsArtifactState::Tracked)
        .map(vcs_issue_text)
        .collect();
    let all_valid = root_artifacts
        .iter()
        .chain(components.iter().flat_map(|component| &component.artifacts))
        .all(|entry| entry.verdict == ValidationVerdict::Valid)
        && vcs_issues.is_empty()
        && inspection.root_diagnostic.is_none()
        && inspection.discovery_error.is_none();
    ValidationReport {
        root_artifacts,
        components,
        root_diagnostic: inspection.root_diagnostic.clone(),
        discovery_error: inspection.discovery_error.clone(),
        vcs_issues,
        all_valid,
    }
}

fn vcs_issue_text(artifact: &VcsArtifactStatus) -> String {
    format!(
        "{}: {}",
        artifact.path.display(),
        artifact.state.description()
    )
}

/// Renders the validation report as Markdown for humans or compact JSON for
/// automation, matching the other command reports.
pub fn render(report: &ValidationReport, json: bool) -> String {
    if json {
        report.to_json()
    } else {
        report.to_markdown()
    }
}
