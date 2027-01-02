//! Read-only classification of Kvist root artifacts.
//!
//! Phase 1 deliberately does not repair or migrate projects.  This module is
//! the single inspection surface used by `init` and `doctor`, so the decision
//! to refuse a project is based on the same checks shown to its owner.

use std::{
    fmt, fs, io,
    path::{Path, PathBuf},
};

use sha2::{Digest, Sha256};

use crate::{
    KvistError, Result,
    artifacts::{
        ARCHITECTURE_VERSION, CONFIGURATION_VERSION, IMPLEMENTATION_RECORD_HEADING,
        IMPLEMENTATION_RECORD_VERSION, IMPLEMENTATION_RECORD_VERSION_MARKER, ROOT_CONTRACT_VERSION,
        ROOT_IMPLEMENTATION_RECORD_PATH, TODO_QUEUE_VERSION, VISION_VERSION,
    },
    component_documents::{self, DocumentDiagnosticKind, DocumentKind},
    config::{self, DiscoveryLimits},
    discovery::{self, ComponentArtifact},
    filesystem::is_link_like,
    task_queue::{self, StalenessCause, StalenessCauseKind, TaskQueue, TaskQueueError, TaskStatus},
    vcs::{self, VcsInspection},
};

/// Required root artifacts, in stable diagnostic order.
pub const REQUIRED_ROOT_ARTIFACT_PATHS: [&str; 9] = [
    "kvist.toml",
    "VISION.md",
    "ARCHITECTURE.md",
    "ROOT_CONTRACT.md",
    "src/REQUIREMENTS.md",
    "src/CONTRACT.md",
    "src/DESIGN.md",
    "src/TODOS.yaml",
    ROOT_IMPLEMENTATION_RECORD_PATH,
];

const GLOBAL_ARTIFACT_COUNT: usize = 4;

/// Root artifact that is machine-local configuration. It must exist and be
/// valid for a current project, but it is not a durable VCS-tracked artifact:
/// local endpoint and toolchain settings must not be forced into version
/// control.
pub const LOCAL_ROOT_ARTIFACT_PATH: &str = "kvist.toml";

/// Maximum supported size for root contract, TODO queue, and implementation records.
/// Sanity bound only: a large component's `TODOS.yaml` or `IMPL.md`
/// must still load.
pub const MAX_ROOT_TEXT_ARTIFACT_BYTES: u64 = 2 * 1024 * 1024;

#[derive(Debug, Clone)]
struct Artifact {
    path: String,
    kind: ArtifactKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArtifactKind {
    Configuration,
    Vision,
    Architecture,
    RootContract,
    ComponentDocument(DocumentKind),
    TodoQueue,
    ImplementationRecord,
}

/// The safe Phase 1 state of a project root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProjectState {
    /// No Kvist root artifact exists.
    Uninitialized,
    /// Every root artifact is a current, valid regular file.
    Current,
    /// Structurally valid global intent contains unresolved recovery placeholders.
    Blocked,
    /// Some, but not all, root artifacts exist and those present are valid.
    Partial,
    /// An artifact has an invalid type or content.
    Invalid,
    /// An artifact declares a well-formed version this binary does not support.
    UnsupportedVersion,
}

impl ProjectState {
    /// Stable lowercase name used by `doctor`.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Uninitialized => "uninitialized",
            Self::Current => "current",
            Self::Blocked => "blocked",
            Self::Partial => "partial",
            Self::Invalid => "invalid",
            Self::UnsupportedVersion => "unsupported-version",
        }
    }
}

impl fmt::Display for ProjectState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.name())
    }
}

/// The inspection result for one required root artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArtifactStatus {
    /// Artifact path relative to the project root.
    pub path: String,
    /// Human-readable status suitable for `doctor`.
    pub status: String,
    /// Whether this artifact exists at the expected location.
    pub exists: bool,
    class: ArtifactClass,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ArtifactClass {
    Missing,
    Valid,
    Blocked,
    Invalid,
    UnsupportedVersion,
}

impl ArtifactStatus {
    /// Whether the artifact is a valid, supported regular file.
    pub fn is_valid(&self) -> bool {
        matches!(self.class, ArtifactClass::Valid | ArtifactClass::Blocked)
    }

    /// Whether a structurally valid global document has a recovery blocker.
    pub fn is_blocked(&self) -> bool {
        self.class == ArtifactClass::Blocked
    }
}

/// A complete, read-only project inspection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectInspection {
    /// Inspected project directory.
    pub project_dir: PathBuf,
    /// Aggregate classification of the inspected artifact inventory.
    pub state: ProjectState,
    /// Per-artifact validation results in stable artifact order.
    pub artifacts: Vec<ArtifactStatus>,
    /// Project-root diagnostic when inspection could not enumerate artifacts.
    pub root_diagnostic: Option<String>,
    /// Read-only durable-artifact tracking inspection.
    pub vcs: VcsInspection,
    /// Read-only toolchain inspection (when the project uses Rust).
    pub toolchain: Option<ToolchainInspection>,
    /// Action the owner can take without Kvist rewriting project content.
    pub guidance: String,
    /// Configured component root when the root project is current.
    pub component_root: Option<PathBuf>,
    /// Per-component inspection results in lexical path order.
    pub components: Vec<ComponentInspection>,
    /// Discovery failure captured without changing root-artifact classification.
    pub discovery_error: Option<String>,
    /// Read-only conversion state inspection for existing-project conversions.
    pub conversion: Option<crate::conversion_state::ConversionInspection>,
}

impl ProjectInspection {
    pub(crate) fn global_state(&self) -> ProjectState {
        if self.root_diagnostic.is_some() {
            return self.state;
        }
        classify_global(&self.artifacts)
    }
}

/// The inspected state of the project's Rust verification prerequisites.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ToolchainInspection {
    /// Whether the project has a root Cargo.lock.
    pub is_rust_project: bool,
    /// Whether a toolchain manifest exists.
    pub manifest_exists: bool,
    /// The toolchain channel (from manifest or pin).
    pub channel: Option<String>,
    /// Whether the prerequisites are ready. `None` requires offline admission.
    pub available: Option<bool>,
    /// Diagnostic message when prerequisites are blocked or need admission.
    pub diagnostic: Option<String>,
}

impl ToolchainInspection {
    pub(crate) fn blocker(&self) -> Option<&str> {
        self.diagnostic
            .as_deref()
            .filter(|_| self.available == Some(false))
    }
}

/// The inspected state of one discovered component.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentState {
    /// All component artifacts and workflow evidence are valid and ready.
    Current,
    /// An artifact uses a well-formed version this binary cannot inspect.
    UnsupportedVersion,
    /// An artifact or required parent contract cannot be validated.
    Invalid,
    /// One or more adjacent component artifacts are absent.
    Missing,
    /// The recorded or freshly derived intent-document evidence is stale.
    Stale,
    /// A current queue contains one or more explicitly blocked tasks.
    /// This is not an execution fence: the component stays runnable,
    /// its dispatchable tasks still run, and `status` names a `next`
    /// from the dispatchable predicate. Blocked tasks are failures
    /// to inspect (`status COMPONENT TASK`), not a component-wide
    /// stop. Only `recovery_blockers` fence the component.
    Blocked,
}

impl ComponentState {
    /// Stable lowercase name used by text and JSON status reports.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::UnsupportedVersion => "unsupported-version",
            Self::Invalid => "invalid",
            Self::Missing => "missing",
            Self::Stale => "stale",
            Self::Blocked => "blocked",
        }
    }
}

/// The inspected state of one adjacent component artifact.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComponentArtifactState {
    /// A supported, valid artifact was read and parsed.
    Valid,
    /// Structurally valid, but unresolved recovery placeholders prevent use.
    Blocked,
    /// No artifact exists at the expected path.
    Missing,
    /// An artifact has an invalid type, encoding, or content.
    Invalid,
    /// An artifact declares a supported-shape but unsupported version.
    UnsupportedVersion,
}

impl ComponentArtifactState {
    /// Stable lowercase name used by text and JSON status reports.
    pub const fn name(self) -> &'static str {
        match self {
            Self::Valid => "valid",
            Self::Blocked => "blocked",
            Self::Missing => "missing",
            Self::Invalid => "invalid",
            Self::UnsupportedVersion => "unsupported-version",
        }
    }
}

/// Status inspection for one adjacent component artifact.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentArtifactInspection {
    /// Filename adjacent to the component directory.
    pub path: &'static str,
    /// Validated artifact state.
    pub state: ComponentArtifactState,
}

/// An attributable recorded or derived intent-document revision mismatch.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RevalidationCause {
    /// The changed local document or immediate-parent contract.
    pub kind: StalenessCauseKind,
    /// Path relative to the component context.
    pub path: String,
    /// Revision recorded when the task queue was reviewed.
    pub expected_revision: String,
    /// Revision observed by this inspection.
    pub observed_revision: String,
}

/// Complete read-only inspection for one discovered component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentInspection {
    /// Component path relative to the configured component root.
    pub path: PathBuf,
    /// Aggregate state with stable precedence.
    pub state: ComponentState,
    /// Adjacent artifact states in requirements, contract, design, queue, record order.
    pub artifacts: Vec<ComponentArtifactInspection>,
    /// Recorded and freshly derived document evidence explaining stale state.
    pub revalidation_causes: Vec<RevalidationCause>,
    /// Why the recorded immediate-parent contract context cannot be used.
    pub context_issue: Option<String>,
    /// Local artifact or immediate-parent contract paths with recovery placeholders.
    pub recovery_blockers: Vec<String>,
}

pub(crate) fn component_relative_dir(inspection: &ProjectInspection, component: &Path) -> PathBuf {
    relative_component_dir(
        inspection
            .component_root
            .as_deref()
            .unwrap_or(Path::new(".")),
        component,
    )
}

fn relative_component_dir(root: &Path, component: &Path) -> PathBuf {
    root.join(component)
        .components()
        .filter(|part| *part != std::path::Component::CurDir)
        .collect()
}

pub(crate) fn is_global_artifact(path: &str) -> bool {
    REQUIRED_ROOT_ARTIFACT_PATHS[..GLOBAL_ARTIFACT_COUNT].contains(&path)
}

pub(crate) fn project_artifacts(
    inspection: &ProjectInspection,
    scoped: bool,
) -> impl Iterator<Item = &ArtifactStatus> {
    let component_dirs: std::collections::BTreeSet<_> = if scoped {
        Default::default()
    } else {
        inspection
            .components
            .iter()
            .map(|component| component_relative_dir(inspection, &component.path))
            .collect()
    };
    inspection.artifacts.iter().filter(move |artifact| {
        is_global_artifact(&artifact.path)
            || (!scoped
                && Path::new(&artifact.path)
                    .parent()
                    .is_none_or(|parent| !component_dirs.contains(parent)))
    })
}

pub(crate) fn tracking_artifacts<'a>(
    inspection: &'a ProjectInspection,
    component: Option<&Path>,
) -> impl Iterator<Item = &'a vcs::VcsArtifactStatus> + use<'a> {
    let directory = component.map(|path| component_relative_dir(inspection, path));
    let parent_contract = directory.as_deref().and_then(|directory| {
        directory
            .ancestors()
            .skip(1)
            .map(|parent| parent.join(ComponentArtifact::Contract.filename()))
            .find(|contract| {
                inspection
                    .vcs
                    .artifacts
                    .iter()
                    .any(|artifact| artifact.path == *contract)
            })
    });
    inspection.vcs.artifacts.iter().filter(move |artifact| {
        directory.as_ref().is_none_or(|directory| {
            artifact.path.to_str().is_some_and(is_global_artifact)
                || artifact.path.parent() == Some(directory.as_path())
                || parent_contract.as_ref() == Some(&artifact.path)
        })
    })
}

impl fmt::Display for ProjectInspection {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        writeln!(
            formatter,
            "project: {}\nstate: {}",
            self.project_dir.display(),
            self.state
        )?;
        if let Some(diagnostic) = &self.root_diagnostic {
            writeln!(formatter, "diagnostic: {diagnostic}")?;
        }

        // Group artifacts: project root artifacts vs component artifacts
        let mut root_artifacts = Vec::new();
        let mut component_artifacts: std::collections::BTreeMap<String, Vec<&ArtifactStatus>> =
            std::collections::BTreeMap::new();

        for artifact in &self.artifacts {
            if let Some((comp, _)) = artifact.path.split_once('/') {
                component_artifacts
                    .entry(comp.to_owned())
                    .or_default()
                    .push(artifact);
            } else {
                root_artifacts.push(artifact);
            }
        }

        if !root_artifacts.is_empty() {
            writeln!(formatter, "\n[Project Artifacts]")?;
            for artifact in root_artifacts {
                writeln!(formatter, "  {}: {}", artifact.path, artifact.status)?;
            }
        }

        for (comp_name, comp_arts) in component_artifacts {
            writeln!(formatter, "\n[Component: {comp_name}]")?;
            for artifact in comp_arts {
                writeln!(formatter, "  {}: {}", artifact.path, artifact.status)?;
            }
        }

        writeln!(formatter, "\n[Version Control]")?;
        writeln!(formatter, "  vcs: {}", self.vcs.summary)?;
        if let Some(repository_root) = &self.vcs.repository_root {
            writeln!(formatter, "  vcs repository: {}", repository_root.display())?;
        }

        let mut vcs_root_artifacts = Vec::new();
        let mut vcs_component_artifacts: std::collections::BTreeMap<
            String,
            Vec<&crate::vcs::VcsArtifactStatus>,
        > = std::collections::BTreeMap::new();

        for artifact in &self.vcs.artifacts {
            let path_str = artifact.path.to_string_lossy();
            if let Some((comp, _)) = path_str.split_once('/') {
                vcs_component_artifacts
                    .entry(comp.to_owned())
                    .or_default()
                    .push(artifact);
            } else {
                vcs_root_artifacts.push(artifact);
            }
        }

        if !vcs_root_artifacts.is_empty() {
            writeln!(formatter, "  [Project Artifacts]")?;
            for artifact in vcs_root_artifacts {
                writeln!(
                    formatter,
                    "    vcs {}: {}",
                    artifact.path.display(),
                    artifact.state.description()
                )?;
            }
        }

        for (comp_name, comp_arts) in vcs_component_artifacts {
            writeln!(formatter, "  [Component: {comp_name}]")?;
            for artifact in comp_arts {
                writeln!(
                    formatter,
                    "    vcs {}: {}",
                    artifact.path.display(),
                    artifact.state.description()
                )?;
            }
        }

        if let Some(diagnostic) = &self.vcs.diagnostic {
            writeln!(formatter, "  vcs diagnostic: {diagnostic}")?;
        }

        if let Some(toolchain) = &self.toolchain
            && toolchain.is_rust_project
        {
            writeln!(formatter, "\n[Rust Toolchain]")?;
            if let Some(channel) = &toolchain.channel {
                writeln!(formatter, "  channel: {}", channel)?;
            }
            if !toolchain.manifest_exists {
                writeln!(formatter, "  manifest: missing")?;
            }
            if let Some(available) = toolchain.available {
                if available {
                    writeln!(formatter, "  available: yes")?;
                } else {
                    writeln!(formatter, "  available: no")?;
                }
            }
            if let Some(diagnostic) = &toolchain.diagnostic {
                writeln!(formatter, "  diagnostic: {}", diagnostic)?;
            }
        }

        if let Some(conversion) = &self.conversion {
            writeln!(formatter, "\n[Conversion State]")?;
            writeln!(formatter, "  state: {}", conversion.state)?;
            if let Some(diagnostic) = &conversion.diagnostic {
                writeln!(formatter, "  diagnostic: {}", diagnostic)?;
            }
        }

        write!(formatter, "\nguidance: {}", self.guidance)
    }
}

/// Inspect host readiness without launching Cargo or changing project state.
pub(crate) fn inspect_toolchain(project_dir: &Path) -> Option<ToolchainInspection> {
    use crate::rust_readiness::Readiness;

    let (available, diagnostic) = match crate::rust_readiness::inspect(project_dir) {
        Ok(Readiness::NotRequired) => return None,
        Ok(Readiness::Ready) => (Some(true), None),
        Ok(Readiness::NeedsOfflineAdmission) => (
            None,
            Some(
                "noncanonical dependencies require offline Cargo admission before task dispatch"
                    .to_owned(),
            ),
        ),
        Err(error) => (Some(false), Some(error.to_string())),
    };
    Some(ToolchainInspection {
        is_rust_project: true,
        manifest_exists: crate::toolchain::manifest_path(project_dir).is_file(),
        channel: crate::toolchain::read_toolchain_pin(project_dir)
            .ok()
            .map(|pin| pin.channel),
        available,
        diagnostic,
    })
}

/// Inspects project artifacts and task readiness without changing anything.
pub fn inspect(project_dir: &Path) -> Result<ProjectInspection> {
    let mut inspection = inspect_artifacts(project_dir)?;
    if inspection.root_diagnostic.is_none() {
        inspection.toolchain = inspect_toolchain(project_dir);
    }
    Ok(inspection)
}

/// Structural inspection for operations that do not dispatch work.
pub(crate) fn inspect_artifacts(project_dir: &Path) -> Result<ProjectInspection> {
    let root_exists = match fs::symlink_metadata(project_dir) {
        Ok(metadata) => {
            let file_type = metadata.file_type();
            if is_link_like(&metadata) || !file_type.is_dir() {
                return Ok(invalid_root_inspection(project_dir));
            }
            true
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect project directory",
                path: project_dir.to_path_buf(),
                source,
            });
        }
    };

    if !root_exists {
        let artifacts = artifacts_for_project(project_dir)?;
        return Ok(ProjectInspection {
            project_dir: project_dir.to_path_buf(),
            state: ProjectState::Uninitialized,
            artifacts: artifacts
                .iter()
                .map(|artifact| missing_status(&artifact.path))
                .collect(),
            root_diagnostic: None,
            vcs: VcsInspection::not_checked(
                "root artifacts do not exist yet; initialize and validate the project first",
            ),
            toolchain: None,
            guidance: "run `kvist init` to create the Phase 1 root artifacts".to_owned(),
            component_root: None,
            components: Vec::new(),
            discovery_error: None,
            conversion: None,
        });
    }

    let artifact_specs = artifacts_for_project(project_dir)?;
    let artifacts = artifact_specs
        .iter()
        .map(|artifact| inspect_artifact(project_dir, artifact))
        .collect::<Result<Vec<_>>>()?;
    let state = classify(&artifacts);
    // Always discover and inspect components, even when the project root state
    // is not current. One invalid component artifact must not block discovery
    // of other valid components or prevent selecting them with `cd`.
    let (config, components, discovery_error) = inspect_configured_components(project_dir)?;
    let vcs = inspect_vcs(
        project_dir,
        classify_global(&artifacts),
        config.as_ref(),
        &components,
        discovery_error.as_deref(),
    );
    let component_root = config.map(|config| config.component_root);
    tracing::debug!(
        project_dir = %project_dir.display(),
        state = state.name(),
        components_count = components.len(),
        "inspected project state"
    );
    // Inspect conversion state for existing-project conversions
    let conversion = match crate::conversion_state::inspect(project_dir) {
        Ok(inspection) => {
            if inspection.state == crate::conversion_state::ConversionState::NotConverted {
                None
            } else {
                Some(inspection)
            }
        }
        Err(error) => {
            tracing::warn!(
                project_dir = %project_dir.display(),
                error = %error,
                "failed to inspect conversion state"
            );
            None
        }
    };

    Ok(ProjectInspection {
        project_dir: project_dir.to_path_buf(),
        state,
        artifacts,
        root_diagnostic: None,
        vcs,
        toolchain: None,
        guidance: guidance(state).to_owned(),
        component_root,
        components,
        discovery_error,
        conversion,
    })
}

/// Relative paths of every TODO queue the inspection validates: the
/// configured root component's queue plus each discovered component queue,
/// in stable artifact order.
pub fn todo_queue_paths(project_dir: &Path) -> Result<Vec<String>> {
    Ok(artifacts_for_project(project_dir)?
        .into_iter()
        .filter(|artifact| artifact.kind == ArtifactKind::TodoQueue)
        .map(|artifact| artifact.path)
        .collect())
}

fn artifacts_for_project(project_dir: &Path) -> Result<Vec<Artifact>> {
    let component_root = config::load(project_dir)
        .map(|configuration| configuration.component_root)
        .unwrap_or_else(|_| PathBuf::from("src"));

    let mut artifacts = vec![
        Artifact {
            path: "kvist.toml".to_owned(),
            kind: ArtifactKind::Configuration,
        },
        Artifact {
            path: "VISION.md".to_owned(),
            kind: ArtifactKind::Vision,
        },
        Artifact {
            path: "ARCHITECTURE.md".to_owned(),
            kind: ArtifactKind::Architecture,
        },
        Artifact {
            path: "ROOT_CONTRACT.md".to_owned(),
            kind: ArtifactKind::RootContract,
        },
    ];

    if component_root == Path::new(".") {
        let discovery = discovery::discover_with_limits(project_dir, DiscoveryLimits::default())?;
        for component in discovery.components {
            let comp_path = component.relative_path;
            for (doc_kind, art_kind) in [
                (
                    DocumentKind::Requirements,
                    ArtifactKind::ComponentDocument(DocumentKind::Requirements),
                ),
                (
                    DocumentKind::Contract,
                    ArtifactKind::ComponentDocument(DocumentKind::Contract),
                ),
                (
                    DocumentKind::Design,
                    ArtifactKind::ComponentDocument(DocumentKind::Design),
                ),
            ] {
                artifacts.push(Artifact {
                    path: comp_path
                        .join(doc_kind.filename())
                        .to_string_lossy()
                        .into_owned(),
                    kind: art_kind,
                });
            }
            artifacts.push(Artifact {
                path: comp_path
                    .join(ComponentArtifact::TaskQueue.filename())
                    .to_string_lossy()
                    .into_owned(),
                kind: ArtifactKind::TodoQueue,
            });
            artifacts.push(Artifact {
                path: comp_path
                    .join(ComponentArtifact::ImplementationRecord.filename())
                    .to_string_lossy()
                    .into_owned(),
                kind: ArtifactKind::ImplementationRecord,
            });
        }
    } else {
        let component_path =
            |filename: &str| component_root.join(filename).to_string_lossy().into_owned();

        artifacts.extend([
            Artifact {
                path: component_path(DocumentKind::Requirements.filename()),
                kind: ArtifactKind::ComponentDocument(DocumentKind::Requirements),
            },
            Artifact {
                path: component_path(DocumentKind::Contract.filename()),
                kind: ArtifactKind::ComponentDocument(DocumentKind::Contract),
            },
            Artifact {
                path: component_path(DocumentKind::Design.filename()),
                kind: ArtifactKind::ComponentDocument(DocumentKind::Design),
            },
            Artifact {
                path: component_path(ComponentArtifact::TaskQueue.filename()),
                kind: ArtifactKind::TodoQueue,
            },
            Artifact {
                path: component_path(ComponentArtifact::ImplementationRecord.filename()),
                kind: ArtifactKind::ImplementationRecord,
            },
        ]);
    }

    Ok(artifacts)
}

fn invalid_root_inspection(project_dir: &Path) -> ProjectInspection {
    ProjectInspection {
        project_dir: project_dir.to_path_buf(),
        state: ProjectState::Invalid,
        artifacts: Vec::new(),
        root_diagnostic: Some(
            "project path must be a real directory, not a file or link-like path".to_owned(),
        ),
        vcs: VcsInspection::not_checked(
            "project root is not a real directory, so durable artifact paths cannot be inspected",
        ),
        toolchain: None,
        guidance: guidance(ProjectState::Invalid).to_owned(),
        component_root: None,
        components: Vec::new(),
        discovery_error: None,
        conversion: None,
    }
}

pub(crate) fn inspect_components(
    project_dir: &Path,
) -> Result<(Option<PathBuf>, Vec<ComponentInspection>, Option<String>)> {
    let (config, components, error) = inspect_configured_components(project_dir)?;
    Ok((
        config.map(|config| config.component_root),
        components,
        error,
    ))
}

fn inspect_configured_components(
    project_dir: &Path,
) -> Result<(
    Option<config::ProjectConfig>,
    Vec<ComponentInspection>,
    Option<String>,
)> {
    let config = match config::load(project_dir) {
        Ok(config) => config,
        Err(error) => return Ok((None, Vec::new(), Some(error.to_string()))),
    };
    let component_root = project_dir.join(&config.component_root);
    let discovery = match discovery::discover_with_limits(&component_root, config.discovery) {
        Ok(discovery) => discovery,
        Err(error) => return Ok((Some(config), Vec::new(), Some(error.to_string()))),
    };

    let components = discovery
        .components
        .iter()
        .map(|component| inspect_component(&component_root, component))
        .collect::<Result<Vec<_>>>()?;
    Ok((Some(config), components, None))
}

fn inspect_component(
    component_root: &Path,
    component: &discovery::Component,
) -> Result<ComponentInspection> {
    let component_dir = component_root.join(&component.relative_path);
    let requirements_path = component_dir.join(ComponentArtifact::Requirements.filename());
    let contract_path = component_dir.join(ComponentArtifact::Contract.filename());
    let design_path = component_dir.join(ComponentArtifact::Design.filename());
    let queue_path = component_dir.join(ComponentArtifact::TaskQueue.filename());
    let implementation_record_path =
        component_dir.join(ComponentArtifact::ImplementationRecord.filename());

    let (requirements_state, requirements_contents) =
        inspect_component_document(DocumentKind::Requirements, &requirements_path)?;
    let (contract_state, contract_contents) =
        inspect_component_document(DocumentKind::Contract, &contract_path)?;
    let (design_state, design_contents) =
        inspect_component_document(DocumentKind::Design, &design_path)?;
    let (queue_state, queue) = inspect_component_queue(&queue_path)?;
    let implementation_record_state =
        inspect_component_implementation_record(&implementation_record_path)?;
    let artifacts = vec![
        ComponentArtifactInspection {
            path: ComponentArtifact::Requirements.filename(),
            state: requirements_state,
        },
        ComponentArtifactInspection {
            path: ComponentArtifact::Contract.filename(),
            state: contract_state,
        },
        ComponentArtifactInspection {
            path: ComponentArtifact::Design.filename(),
            state: design_state,
        },
        ComponentArtifactInspection {
            path: ComponentArtifact::TaskQueue.filename(),
            state: queue_state,
        },
        ComponentArtifactInspection {
            path: ComponentArtifact::ImplementationRecord.filename(),
            state: implementation_record_state,
        },
    ];

    let mut revalidation_causes = Vec::new();
    let mut context_issue = None;
    let mut recovery_blockers = artifacts
        .iter()
        .filter(|artifact| artifact.state == ComponentArtifactState::Blocked)
        .map(|artifact| artifact.path.to_owned())
        .collect::<Vec<_>>();
    let mut queue_is_stale = false;
    let mut has_blocked_task = false;
    if let Some(queue) = queue {
        queue_is_stale = matches!(
            queue.component.revalidation.state,
            task_queue::RevalidationState::Stale
        );
        revalidation_causes.extend(
            queue
                .component
                .revalidation
                .causes
                .iter()
                .map(revalidation_cause),
        );

        if let Some(contents) = requirements_contents.as_deref() {
            add_revision_cause(
                &mut revalidation_causes,
                StalenessCauseKind::ComponentRequirementsRevisionChanged,
                ComponentArtifact::Requirements.filename(),
                &queue.component.requirements_revision,
                sha256_revision(contents),
            );
        }
        if let Some(contents) = contract_contents.as_deref() {
            add_revision_cause(
                &mut revalidation_causes,
                StalenessCauseKind::ComponentContractRevisionChanged,
                ComponentArtifact::Contract.filename(),
                &queue.component.contract_revision,
                sha256_revision(contents),
            );
        }
        if let Some(contents) = design_contents.as_deref() {
            add_revision_cause(
                &mut revalidation_causes,
                StalenessCauseKind::ComponentDesignRevisionChanged,
                ComponentArtifact::Design.filename(),
                &queue.component.design_revision,
                sha256_revision(contents),
            );
        }

        let parent_info =
            discovery::find_parent_component(component_root, &component.relative_path)?;
        match (&queue.component.parent_contract, parent_info) {
            (None, None) => {}
            (Some(parent), None) => {
                context_issue = Some(format!(
                    "TODOS.yaml records parent contract {}, but no ancestor component was found",
                    parent.path
                ));
            }
            (None, Some((_, parent_relative_path))) => {
                let expected =
                    relative_parent_contract_path(&component.relative_path, &parent_relative_path);
                context_issue = Some(format!(
                    "TODOS.yaml has no parent contract reference to {expected}"
                ));
            }
            (Some(parent), Some((parent_component_dir, parent_relative_path))) => {
                let parent_contract =
                    parent_component_dir.join(ComponentArtifact::Contract.filename());
                let (state, contents) =
                    inspect_component_document(DocumentKind::Contract, &parent_contract)?;
                let relative_parent_path =
                    relative_parent_contract_path(&component.relative_path, &parent_relative_path);
                if !matches!(
                    state,
                    ComponentArtifactState::Valid | ComponentArtifactState::Blocked
                ) {
                    context_issue = Some(format!(
                        "Parent contract {relative_parent_path} is {}",
                        state.name()
                    ));
                } else if let Some(contents) = contents {
                    if state == ComponentArtifactState::Blocked {
                        recovery_blockers.push(relative_parent_path.clone());
                    }
                    if parent.path != relative_parent_path {
                        context_issue = Some(format!(
                            "TODOS.yaml records parent contract {}; expected {relative_parent_path}",
                            parent.path
                        ));
                    }
                    add_revision_cause(
                        &mut revalidation_causes,
                        StalenessCauseKind::ParentContractRevisionChanged,
                        &relative_parent_path,
                        &parent.revision,
                        sha256_revision(&contents),
                    );
                }
            }
        }
        has_blocked_task = queue
            .tasks
            .iter()
            .any(|task| task.status == TaskStatus::Blocked);
    }

    let state = if artifacts
        .iter()
        .any(|artifact| artifact.state == ComponentArtifactState::UnsupportedVersion)
    {
        ComponentState::UnsupportedVersion
    } else if artifacts
        .iter()
        .any(|artifact| artifact.state == ComponentArtifactState::Invalid)
        || context_issue.is_some()
    {
        ComponentState::Invalid
    } else if artifacts
        .iter()
        .any(|artifact| artifact.state == ComponentArtifactState::Missing)
    {
        ComponentState::Missing
    } else if !recovery_blockers.is_empty() {
        ComponentState::Blocked
    } else if queue_is_stale || !revalidation_causes.is_empty() {
        ComponentState::Stale
    } else if has_blocked_task {
        ComponentState::Blocked
    } else {
        ComponentState::Current
    };

    Ok(ComponentInspection {
        path: if is_component_root(&component.relative_path) {
            PathBuf::from(".")
        } else {
            component.relative_path.clone()
        },
        state,
        artifacts,
        revalidation_causes,
        context_issue,
        recovery_blockers,
    })
}

fn is_component_root(path: &Path) -> bool {
    path.as_os_str().is_empty() || path == Path::new(".")
}

pub(crate) fn relative_parent_contract_path(
    relative_path: &Path,
    parent_relative_path: &Path,
) -> String {
    if parent_relative_path.as_os_str().is_empty() || parent_relative_path == Path::new(".") {
        let depth = relative_path.components().count();
        let mut path = String::new();
        for _ in 0..depth {
            path.push_str("../");
        }
        path.push_str("CONTRACT.md");
        path
    } else {
        let child_depth = relative_path.components().count();
        let parent_depth = parent_relative_path.components().count();
        let mut path = String::new();
        for _ in 0..(child_depth - parent_depth) {
            path.push_str("../");
        }
        path.push_str("CONTRACT.md");
        path
    }
}

fn revalidation_cause(cause: &StalenessCause) -> RevalidationCause {
    RevalidationCause {
        kind: cause.kind,
        path: cause.path.clone(),
        expected_revision: cause.expected_revision.clone(),
        observed_revision: cause.observed_revision.clone(),
    }
}

fn add_revision_cause(
    causes: &mut Vec<RevalidationCause>,
    kind: StalenessCauseKind,
    path: &str,
    expected_revision: &str,
    observed_revision: String,
) {
    if expected_revision == observed_revision {
        return;
    }
    let cause = RevalidationCause {
        kind,
        path: path.to_owned(),
        expected_revision: expected_revision.to_owned(),
        observed_revision,
    };
    if !causes.contains(&cause) {
        causes.push(cause);
    }
}

fn sha256_revision(contents: &str) -> String {
    format!(
        "sha256:{}",
        hex::encode(Sha256::digest(contents.as_bytes()))
    )
}

fn inspect_component_document(
    kind: DocumentKind,
    path: &Path,
) -> Result<(ComponentArtifactState, Option<String>)> {
    let Some(contents) = read_component_text_artifact(path)? else {
        return Ok((component_path_state(path)?, None));
    };
    let validation = component_documents::validate(kind, &contents);
    if validation.is_valid() {
        let state = if crate::markdown_structure::blockers(&contents).is_empty() {
            ComponentArtifactState::Valid
        } else {
            ComponentArtifactState::Blocked
        };
        Ok((state, Some(contents)))
    } else if validation.diagnostics.iter().any(|diagnostic| {
        matches!(
            diagnostic.kind,
            DocumentDiagnosticKind::UnsupportedTemplateVersion { .. }
        )
    }) {
        Ok((ComponentArtifactState::UnsupportedVersion, None))
    } else {
        Ok((ComponentArtifactState::Invalid, None))
    }
}

fn inspect_component_queue(path: &Path) -> Result<(ComponentArtifactState, Option<TaskQueue>)> {
    let Some(contents) = read_component_text_artifact(path)? else {
        return Ok((component_path_state(path)?, None));
    };
    match task_queue::parse(&contents) {
        Ok(queue) => Ok((ComponentArtifactState::Valid, Some(queue))),
        Err(TaskQueueError::UnsupportedVersion { .. }) => {
            Ok((ComponentArtifactState::UnsupportedVersion, None))
        }
        Err(_) => Ok((ComponentArtifactState::Invalid, None)),
    }
}

fn inspect_component_implementation_record(path: &Path) -> Result<ComponentArtifactState> {
    let Some(contents) = read_component_text_artifact(path)? else {
        return component_path_state(path);
    };
    Ok(markdown_component_state(
        &contents,
        IMPLEMENTATION_RECORD_VERSION_MARKER,
        IMPLEMENTATION_RECORD_VERSION,
        IMPLEMENTATION_RECORD_HEADING,
    ))
}

fn read_component_text_artifact(path: &Path) -> Result<Option<String>> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect component artifact",
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if is_link_like(&metadata) || !metadata.file_type().is_file() {
        return Ok(None);
    }
    if metadata.len() > MAX_ROOT_TEXT_ARTIFACT_BYTES {
        return Ok(None);
    }
    match fs::read_to_string(path) {
        Ok(contents) => Ok(Some(contents)),
        Err(source) if source.kind() == io::ErrorKind::InvalidData => Ok(None),
        Err(error) => {
            tracing::debug!(path = %path.display(), %error, "component artifact is unreadable");
            Ok(None)
        }
    }
}

fn component_path_state(path: &Path) -> Result<ComponentArtifactState> {
    match fs::symlink_metadata(path) {
        Ok(_) => Ok(ComponentArtifactState::Invalid),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Ok(ComponentArtifactState::Missing)
        }
        Err(source) => Err(KvistError::Io {
            operation: "inspect component artifact",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn markdown_component_state(
    contents: &str,
    marker_name: &str,
    supported_version: u32,
    required_heading: &str,
) -> ComponentArtifactState {
    let expected_prefix = format!("<!-- {marker_name}: ");
    let first_line = contents.lines().next().unwrap_or_default();
    let Some(version_text) = first_line
        .strip_prefix(&expected_prefix)
        .and_then(|value| value.strip_suffix(" -->"))
    else {
        return ComponentArtifactState::Invalid;
    };
    let Ok(version) = version_text.parse::<u32>() else {
        return ComponentArtifactState::Invalid;
    };
    if version == 0 {
        return ComponentArtifactState::Invalid;
    }
    if version != supported_version {
        return ComponentArtifactState::UnsupportedVersion;
    }
    if !crate::markdown_structure::scan(contents)
        .iter()
        .any(|line| line.heading == Some(1) && line.text == required_heading)
    {
        return ComponentArtifactState::Invalid;
    }
    if crate::markdown_structure::blockers(contents).is_empty() {
        ComponentArtifactState::Valid
    } else {
        ComponentArtifactState::Blocked
    }
}

fn inspect_vcs(
    project_dir: &Path,
    state: ProjectState,
    config: Option<&config::ProjectConfig>,
    components: &[ComponentInspection],
    discovery_error: Option<&str>,
) -> VcsInspection {
    if state != ProjectState::Current {
        return VcsInspection::not_checked(
            "root artifact state is not current; repair it before checking durable-artifact tracking",
        );
    }
    if let Some(error) = discovery_error {
        let operation = if config.is_some() {
            "discover component artifacts"
        } else {
            "load current project configuration"
        };
        return VcsInspection::not_checked(format!(
            "cannot {operation} for VCS inspection: {error}"
        ));
    }
    let Some(config) = config else {
        return VcsInspection::not_checked(
            "project configuration is unavailable for VCS inspection",
        );
    };
    let component_root = &config.component_root;
    let mut required_paths = REQUIRED_ROOT_ARTIFACT_PATHS[..GLOBAL_ARTIFACT_COUNT]
        .iter()
        .filter(|path| **path != LOCAL_ROOT_ARTIFACT_PATH)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    for component in components {
        let component_dir = relative_component_dir(component_root, &component.path);
        for artifact in discovery::REQUIRED_ARTIFACTS {
            required_paths.push(component_dir.join(artifact.filename()));
        }
    }

    vcs::inspect(project_dir, config.vcs, required_paths)
}

/// Reuses ordinary validators for an explicitly inventoried recovery artifact.
pub(crate) fn inspect_recovery_artifact(project_dir: &Path, path: &str) -> Result<ArtifactStatus> {
    let filename = Path::new(path).file_name().and_then(|name| name.to_str());
    let kind = match filename {
        Some("kvist.toml") => ArtifactKind::Configuration,
        Some("VISION.md") => ArtifactKind::Vision,
        Some("ARCHITECTURE.md") => ArtifactKind::Architecture,
        Some("ROOT_CONTRACT.md") => ArtifactKind::RootContract,
        Some("REQUIREMENTS.md") => ArtifactKind::ComponentDocument(DocumentKind::Requirements),
        Some("CONTRACT.md") => ArtifactKind::ComponentDocument(DocumentKind::Contract),
        Some("DESIGN.md") => ArtifactKind::ComponentDocument(DocumentKind::Design),
        Some("TODOS.yaml") => ArtifactKind::TodoQueue,
        Some("IMPL.md") => ArtifactKind::ImplementationRecord,
        _ => {
            return Err(KvistError::RepairFailed {
                reason: format!("unknown recovery artifact `{path}`"),
            });
        }
    };
    inspect_artifact(
        project_dir,
        &Artifact {
            path: path.to_owned(),
            kind,
        },
    )
}

fn inspect_artifact(project_dir: &Path, artifact: &Artifact) -> Result<ArtifactStatus> {
    let path = project_dir.join(&artifact.path);
    if let Some(parent_problem) = parent_problem(project_dir, &artifact.path)? {
        return Ok(ArtifactStatus {
            path: artifact.path.clone(),
            status: parent_problem,
            exists: false,
            class: ArtifactClass::Invalid,
        });
    }

    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(missing_status(&artifact.path));
        }
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect root artifact",
                path,
                source,
            });
        }
    };
    let file_type = metadata.file_type();
    if is_link_like(&metadata) {
        return Ok(invalid_status(&artifact.path, "invalid (link-like path)"));
    }
    if !file_type.is_file() {
        return Ok(invalid_status(
            &artifact.path,
            "invalid (must be a regular file)",
        ));
    }

    match validate_artifact(project_dir, artifact) {
        Err(error @ KvistError::Io { .. }) if !is_global_artifact(&artifact.path) => {
            Ok(invalid_status(&artifact.path, format!("invalid ({error})")))
        }
        result => result,
    }
}

fn parent_problem(project_dir: &Path, relative_path: &str) -> Result<Option<String>> {
    let Some(parent) = Path::new(relative_path).parent() else {
        return Ok(None);
    };
    if parent.as_os_str().is_empty() {
        return Ok(None);
    }
    let path = project_dir.join(parent);
    match fs::symlink_metadata(&path) {
        Ok(metadata) if is_link_like(&metadata) => Ok(Some(format!(
            "invalid (parent `{}` is link-like)",
            parent.display()
        ))),
        Ok(metadata) if !metadata.file_type().is_dir() => Ok(Some(format!(
            "invalid (parent `{}` is not a directory)",
            parent.display()
        ))),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(KvistError::Io {
            operation: "inspect root artifact parent",
            path,
            source,
        }),
    }
}

fn validate_artifact(project_dir: &Path, artifact: &Artifact) -> Result<ArtifactStatus> {
    let path = project_dir.join(&artifact.path);
    match artifact.kind {
        ArtifactKind::Configuration => match config::load(project_dir) {
            Ok(_) => Ok(valid_status(
                &artifact.path,
                format!("valid (configuration version {CONFIGURATION_VERSION})"),
            )),
            Err(KvistError::UnsupportedProjectConfigurationVersion { version, .. }) => {
                Ok(unsupported_status(
                    &artifact.path,
                    format!(
                        "unsupported version {version} (supported configuration version {CONFIGURATION_VERSION})"
                    ),
                ))
            }
            Err(error) => Ok(invalid_status(&artifact.path, format!("invalid ({error})"))),
        },
        ArtifactKind::Vision => validate_markdown_version(
            &artifact.path,
            &path,
            "kvist-vision-version",
            VISION_VERSION,
            "# Project Vision",
        ),
        ArtifactKind::Architecture => validate_markdown_version(
            &artifact.path,
            &path,
            "kvist-architecture-version",
            ARCHITECTURE_VERSION,
            "# Project Architecture",
        ),
        ArtifactKind::RootContract => validate_markdown_version(
            &artifact.path,
            &path,
            "kvist-root-contract-version",
            ROOT_CONTRACT_VERSION,
            "# Kvist Root Contract",
        ),
        ArtifactKind::ComponentDocument(kind) => {
            let validation = match component_documents::validate_file(kind, &path) {
                Ok(validation) => validation,
                Err(KvistError::ComponentDocumentTooLarge { .. }) => {
                    return Ok(invalid_status(
                        &artifact.path,
                        format!(
                            "invalid (exceeds the {MAX_ROOT_TEXT_ARTIFACT_BYTES}-byte root artifact limit)"
                        ),
                    ));
                }
                Err(
                    KvistError::ComponentDocumentIsSymlink { .. }
                    | KvistError::ComponentDocumentNotFile { .. },
                ) => {
                    return Ok(invalid_status(
                        &artifact.path,
                        "invalid (must be a regular non-symbolic-link file)",
                    ));
                }
                Err(KvistError::Io { source, .. })
                    if source.kind() == io::ErrorKind::InvalidData =>
                {
                    return Ok(invalid_status(
                        &artifact.path,
                        "invalid (must be valid UTF-8)",
                    ));
                }
                Err(error) => return Err(error),
            };
            if validation.is_valid() {
                Ok(valid_status(
                    &artifact.path,
                    if validation.recovery_blockers.is_empty() {
                        format!("valid ({} version {})", kind.filename(), kind.version())
                    } else {
                        format!(
                            "valid but blocked (unresolved recovery placeholders: {})",
                            validation.recovery_blockers.join("; ")
                        )
                    },
                ))
            } else if let Some(DocumentDiagnosticKind::UnsupportedTemplateVersion {
                found, ..
            }) =
                validation
                    .diagnostics
                    .iter()
                    .find_map(|diagnostic| match &diagnostic.kind {
                        kind @ DocumentDiagnosticKind::UnsupportedTemplateVersion { .. } => {
                            Some(kind)
                        }
                        _ => None,
                    })
            {
                Ok(unsupported_status(
                    &artifact.path,
                    format!(
                        "unsupported version {found} (supported {} version {})",
                        kind.filename(),
                        kind.version()
                    ),
                ))
            } else {
                Ok(invalid_status(
                    &artifact.path,
                    format!(
                        "invalid ({})",
                        component_documents::format_diagnostics(&validation.diagnostics)
                    ),
                ))
            }
        }
        ArtifactKind::TodoQueue => validate_todo_queue(&artifact.path, &path),
        ArtifactKind::ImplementationRecord => validate_markdown_version(
            &artifact.path,
            &path,
            IMPLEMENTATION_RECORD_VERSION_MARKER,
            IMPLEMENTATION_RECORD_VERSION,
            IMPLEMENTATION_RECORD_HEADING,
        ),
    }
}

fn validate_markdown_version(
    relative_path: &str,
    path: &Path,
    marker_name: &str,
    supported_version: u32,
    required_heading: &str,
) -> Result<ArtifactStatus> {
    let contents = match read_root_text_artifact(relative_path, path)? {
        Ok(contents) => contents,
        Err(status) => return Ok(status),
    };
    let expected_prefix = format!("<!-- {marker_name}: ");
    let first_line = contents.lines().next().unwrap_or_default();
    let Some(version_text) = first_line
        .strip_prefix(&expected_prefix)
        .and_then(|value| value.strip_suffix(" -->"))
    else {
        return Ok(invalid_status(
            relative_path,
            format!("invalid (line 1 must be `{expected_prefix}<positive integer> -->`)"),
        ));
    };
    let Ok(version) = version_text.parse::<u32>() else {
        return Ok(invalid_status(
            relative_path,
            "invalid (version must be a positive integer)",
        ));
    };
    if version == 0 {
        return Ok(invalid_status(
            relative_path,
            "invalid (version must be a positive integer)",
        ));
    }
    if version != supported_version {
        return Ok(unsupported_status(
            relative_path,
            format!("unsupported version {version} (supported version {supported_version})"),
        ));
    }
    if !crate::markdown_structure::scan(&contents)
        .iter()
        .any(|line| line.heading == Some(1) && line.text == required_heading)
    {
        return Ok(invalid_status(
            relative_path,
            format!("invalid (missing required heading `{required_heading}`)"),
        ));
    }
    let blockers = crate::markdown_structure::blockers(&contents);
    if !blockers.is_empty() {
        let mut status = valid_status(
            relative_path,
            format!(
                "valid but blocked (unresolved recovery placeholders: {})",
                blockers.join("; ")
            ),
        );
        if matches!(
            relative_path,
            "VISION.md" | "ARCHITECTURE.md" | "ROOT_CONTRACT.md"
        ) {
            status.class = ArtifactClass::Blocked;
        }
        return Ok(status);
    }
    Ok(valid_status(
        relative_path,
        format!("valid (version {supported_version})"),
    ))
}

fn validate_todo_queue(relative_path: &str, path: &Path) -> Result<ArtifactStatus> {
    let contents = match read_root_text_artifact(relative_path, path)? {
        Ok(contents) => contents,
        Err(status) => return Ok(status),
    };
    match task_queue::parse(&contents) {
        Ok(_) => Ok(valid_status(
            relative_path,
            format!("valid (TODO queue version {TODO_QUEUE_VERSION})"),
        )),
        Err(TaskQueueError::UnsupportedVersion { found, .. }) => Ok(unsupported_status(
            relative_path,
            format!(
                "unsupported version {found} (supported TODO queue version {TODO_QUEUE_VERSION})"
            ),
        )),
        Err(error) => Ok(invalid_status(relative_path, format!("invalid ({error})"))),
    }
}

fn read_root_text_artifact(
    relative_path: &str,
    path: &Path,
) -> Result<std::result::Result<String, ArtifactStatus>> {
    let metadata = fs::metadata(path).map_err(|source| KvistError::Io {
        operation: "inspect root artifact",
        path: path.to_path_buf(),
        source,
    })?;
    if metadata.len() > MAX_ROOT_TEXT_ARTIFACT_BYTES {
        return Ok(Err(invalid_status(
            relative_path,
            format!(
                "invalid (exceeds the {MAX_ROOT_TEXT_ARTIFACT_BYTES}-byte root artifact limit)"
            ),
        )));
    }

    match fs::read_to_string(path) {
        Ok(contents) => Ok(Ok(contents)),
        Err(source) if source.kind() == io::ErrorKind::InvalidData => Ok(Err(invalid_status(
            relative_path,
            "invalid (must be valid UTF-8)",
        ))),
        Err(source) => Err(KvistError::Io {
            operation: "read root artifact",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn classify_global(artifacts: &[ArtifactStatus]) -> ProjectState {
    // Shared artifacts are always at the start of the inventory, including
    // in a scoped inspection.
    classify(&artifacts[..artifacts.len().min(GLOBAL_ARTIFACT_COUNT)])
}

fn classify(artifacts: &[ArtifactStatus]) -> ProjectState {
    if artifacts
        .iter()
        .any(|artifact| artifact.class == ArtifactClass::UnsupportedVersion)
    {
        ProjectState::UnsupportedVersion
    } else if artifacts
        .iter()
        .any(|artifact| artifact.class == ArtifactClass::Invalid)
    {
        ProjectState::Invalid
    } else if artifacts
        .iter()
        .all(|artifact| artifact.class == ArtifactClass::Missing)
    {
        ProjectState::Uninitialized
    } else if artifacts.iter().all(ArtifactStatus::is_valid) {
        if artifacts.iter().any(ArtifactStatus::is_blocked) {
            ProjectState::Blocked
        } else {
            ProjectState::Current
        }
    } else {
        ProjectState::Partial
    }
}

fn guidance(state: ProjectState) -> &'static str {
    match state {
        ProjectState::Uninitialized => "run `kvist init` to create the Phase 1 root artifacts",
        ProjectState::Current => "project is ready for Phase 1 read-only commands",
        ProjectState::Blocked => {
            "resolve `kvist-recovery-blocker` placeholders in global intent before component acceptance or task execution; structural validity is not readiness"
        }
        ProjectState::Partial | ProjectState::Invalid | ProjectState::UnsupportedVersion => {
            "run `kvist repair --dry-run` to inspect backed-up recovery; `kvist repair` applies lossless metadata repairs. Destructive recovery requires exact approval; unsupported versions require an explicit reset."
        }
    }
}

fn missing_status(path: &str) -> ArtifactStatus {
    ArtifactStatus {
        path: path.to_owned(),
        status: "missing".to_owned(),
        exists: false,
        class: ArtifactClass::Missing,
    }
}

fn valid_status(path: &str, status: String) -> ArtifactStatus {
    ArtifactStatus {
        path: path.to_owned(),
        status,
        exists: true,
        class: ArtifactClass::Valid,
    }
}

fn invalid_status(path: &str, status: impl Into<String>) -> ArtifactStatus {
    ArtifactStatus {
        path: path.to_owned(),
        status: status.into(),
        exists: true,
        class: ArtifactClass::Invalid,
    }
}

fn unsupported_status(path: &str, status: String) -> ArtifactStatus {
    ArtifactStatus {
        path: path.to_owned(),
        status,
        exists: true,
        class: ArtifactClass::UnsupportedVersion,
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use crate::{artifacts::root_artifacts, init::initialize};

    use super::*;

    #[test]
    fn independent_version_domains_are_declared() {
        assert_eq!(CONFIGURATION_VERSION, 1);
        assert_eq!(VISION_VERSION, 1);
        assert_eq!(ARCHITECTURE_VERSION, 1);
        assert_eq!(ROOT_CONTRACT_VERSION, 1);
        assert_eq!(component_documents::REQUIREMENTS_VERSION, 1);
        assert_eq!(component_documents::CONTRACT_VERSION, 1);
        assert_eq!(component_documents::DESIGN_VERSION, 1);
        assert_eq!(TODO_QUEUE_VERSION, 1);
        assert_eq!(IMPLEMENTATION_RECORD_VERSION, 1);
    }

    #[test]
    fn classifies_every_project_state() {
        let uninitialized = TempDir::new().expect("workspace");
        assert_eq!(
            inspect(uninitialized.path()).expect("inspect").state,
            ProjectState::Uninitialized
        );

        let current = TempDir::new().expect("workspace");
        initialize(current.path()).expect("initialize");
        assert_eq!(
            inspect(current.path()).expect("inspect").state,
            ProjectState::Current
        );

        let partial = TempDir::new().expect("workspace");
        fs::write(
            partial.path().join("kvist.toml"),
            root_artifacts()[0].contents,
        )
        .expect("write");
        assert_eq!(
            inspect(partial.path()).expect("inspect").state,
            ProjectState::Partial
        );

        let invalid = TempDir::new().expect("workspace");
        initialize(invalid.path()).expect("initialize");
        fs::write(invalid.path().join("ROOT_CONTRACT.md"), "not a contract").expect("write");
        assert_eq!(
            inspect(invalid.path()).expect("inspect").state,
            ProjectState::Invalid
        );

        let unsupported = TempDir::new().expect("workspace");
        initialize(unsupported.path()).expect("initialize");
        fs::write(
            unsupported.path().join("src/TODOS.yaml"),
            "schema_version: 99\ntasks: []\n",
        )
        .expect("write");
        assert_eq!(
            inspect(unsupported.path()).expect("inspect").state,
            ProjectState::UnsupportedVersion
        );
    }
}
