use std::{
    io::{self, Write},
    path::PathBuf,
};

use thiserror::Error;

use crate::{config::Role, context::PROJECT_MARKER};

/// Whether an architect handoff already guided a stalled attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefinementReferral {
    /// Request guidance before continuing this run.
    New,
    /// Leave the phase pending until a later run.
    Repeated,
}

/// Errors that Kvist can report independently of its presentation layer.
#[derive(Debug, Error)]
#[non_exhaustive]
pub enum KvistError {
    /// Forma proposal lifecycle or governance violation (Exit Code 5).
    #[error("forma governance violation: {reason}")]
    FormaViolation {
        /// Actionable explanation of the violated Forma rule.
        reason: String,
    },
    /// Artifact recovery could not safely plan or retain an operation.
    #[error("artifact recovery failed: {reason}")]
    RepairFailed {
        /// Actionable explanation, including backup location on partial failure.
        reason: String,
    },
    /// Sandbox preparation or execution failed, including isolation availability.
    #[error("sandbox runner `{runner}` preparation or execution failed: {reason}")]
    SandboxUnavailable { runner: String, reason: String },
    /// The Cargo projection could not be prepared before sandbox dispatch.
    #[error(
        "authoring Cargo projection for `{component}` (workspace `{workspace}`) is unavailable before sandbox dispatch: {source}"
    )]
    AuthoringCargoContextUnavailable {
        component: PathBuf,
        workspace: PathBuf,
        #[source]
        source: Box<KvistError>,
    },
    /// The local public-contract writer request could not be prepared.
    #[error(
        "public-contract authoring request for `{component}` could not be prepared before launch: {source}"
    )]
    AuthoringContractRequestUnavailable {
        component: PathBuf,
        #[source]
        source: Box<KvistError>,
    },
    /// The locally generated authoring request failed validation before launch.
    #[error("authoring sandbox request for `{component}` rejected before launch: {source}")]
    AuthoringSandboxRequestRejected {
        component: PathBuf,
        #[source]
        source: galla::validation::ProtocolError,
    },
    /// A command-line syntax or help error produced by the parser.
    #[error(transparent)]
    ArgumentParsing(#[from] clap::Error),
    /// VCS-specific errors from Git operations.
    #[error("VCS operation failed: {reason}")]
    VcsUnavailable { reason: String },
    /// The requested project location is not a real directory.
    #[error("project directory `{path}` must be a directory")]
    ProjectPathNotDirectory {
        /// Path supplied to `kvist init`.
        path: PathBuf,
    },
    /// Initialization would follow a project-root symbolic link.
    #[error("refusing to initialize through link-like path `{path}` (symbolic link)")]
    ProjectPathIsSymlink {
        /// Symbolic-link path supplied to `kvist init`.
        path: PathBuf,
    },
    /// An artifact parent is not a real directory.
    #[error("artifact parent `{path}` must be a directory")]
    ArtifactParentNotDirectory {
        /// Invalid parent path.
        path: PathBuf,
    },
    /// Initialization would follow an artifact-directory symbolic link.
    #[error("refusing to write artifacts through link-like path `{path}` (symbolic link)")]
    ArtifactParentIsSymlink {
        /// Symbolic-link parent path.
        path: PathBuf,
    },
    /// An existing artifact path is not a regular file.
    #[error("artifact path `{path}` must be a regular file")]
    ArtifactPathNotFile {
        /// Invalid artifact path.
        path: PathBuf,
    },
    /// Existing Kvist artifacts require an explicit user decision.
    #[error(
        "cannot initialize `{project_dir}` because Kvist artifacts already exist: {artifacts:?}; \
         inspect or remove them explicitly before retrying"
    )]
    ExistingArtifacts {
        /// Project root that contains the conflict.
        project_dir: PathBuf,
        /// Existing generated artifact paths.
        artifacts: Vec<PathBuf>,
    },
    /// An error occurred during repository import.
    #[error("import failed: {reason}")]
    ImportFailed {
        /// Explanation of the import failure.
        reason: String,
    },
    /// A prompt source could not provide safe, usable prompt text.
    #[error("invalid prompt input: {reason}")]
    InvalidPromptInput {
        /// Actionable prompt-input diagnostic.
        reason: String,
    },
    /// Interactive agent configuration could not be completed safely.
    #[error("agent setup failed: {reason}")]
    AgentSetupFailed {
        /// Actionable setup diagnostic.
        reason: String,
    },
    /// Interactive agent configuration was cancelled by the user.
    #[error("agent setup cancelled")]
    AgentSetupCancelled,
    /// The interactive shell could not attach to an interactive terminal.
    #[error("interactive shell requires an interactive terminal: {reason}")]
    ShellNotInteractive {
        /// Actionable explanation of the terminal condition.
        reason: String,
    },
    /// Skott session launch failed.
    #[error("Skott session launch failed: {reason}")]
    SkottLaunchFailed {
        /// Explanation of the launch failure.
        reason: String,
    },
    /// Skott session attach failed.
    #[error("Skott session attach failed: {reason}")]
    SkottAttachFailed {
        /// Explanation of the attach failure.
        reason: String,
    },
    /// Skott communication failed.
    #[error("Skott communication failed: {reason}")]
    SkottCommunicationFailed {
        /// Explanation of the communication failure.
        reason: String,
    },
    /// A theme spec file failed validation.
    #[error("theme spec is invalid: {reason}")]
    ThemeSpecInvalid {
        /// Actionable validation diagnostic.
        reason: String,
    },
    /// A theme spec file exceeds the accepted size bound.
    #[error("theme spec `{path}` exceeds the maximum size of {max_bytes} bytes")]
    ThemeSpecTooLarge {
        /// Theme spec path that is too large.
        path: PathBuf,
        /// Maximum accepted size in bytes.
        max_bytes: u64,
    },
    /// A theme preference value is not usable (unknown name, relative path).
    #[error(
        "invalid theme preference `{value}`; use `dark`, `light`, a registered theme name, or an absolute path to a theme.toml"
    )]
    ThemePreferenceInvalid {
        /// The rejected preference value.
        value: String,
    },
    /// The reusable agent runtime rejected or failed an operation.
    #[error(transparent)]
    Sav(#[from] sav::Error),

    #[error(transparent)]
    Runtime(#[from] sav::runtime::Error),
    /// A project is not safe for `init` to modify.
    #[error(
        "cannot initialize `{project_dir}` because its Kvist project state is {state}; \
         run `kvist doctor {project_dir}` and repair or migrate it explicitly"
    )]
    ProjectStateNotInitializable {
        /// Project root that was inspected.
        project_dir: PathBuf,
        /// State reported by the read-only inspector.
        state: String,
    },
    /// The component root does not exist.
    #[error("component root `{path}` does not exist")]
    ComponentRootNotFound {
        /// Missing component-root path.
        path: PathBuf,
    },
    /// The component root is not a real directory.
    #[error("component root `{path}` must be a directory")]
    ComponentRootNotDirectory {
        /// Invalid component-root path.
        path: PathBuf,
    },
    /// Discovery would follow a symbolic-link component root.
    #[error("refusing to discover components through link-like path `{path}` (symbolic link)")]
    ComponentRootIsSymlink {
        /// Symbolic-link component-root path.
        path: PathBuf,
    },
    /// Discovery encountered a link-like descendant.
    #[error("refusing to inspect link-like component path `{path}`")]
    ComponentDiscoveryLinkLikePath {
        /// Link-like path that would otherwise be inspected or traversed.
        path: PathBuf,
    },
    /// Discovery reached the configured traversal bound.
    #[error(
        "component discovery reached its maximum depth of {max_depth} at `{path}`; \
         reduce nesting or make the traversal bound configurable"
    )]
    ComponentDiscoveryDepthExceeded {
        /// Directory at the traversal boundary.
        path: PathBuf,
        /// Maximum allowed depth below the component root.
        max_depth: usize,
    },
    /// Discovery has inspected too many directories.
    #[error(
        "component discovery exceeded its maximum of {max_directories} scanned directories at `{path}`"
    )]
    ComponentDiscoveryDirectoryLimitExceeded {
        /// Directory that would exceed the limit.
        path: PathBuf,
        /// Configured directory limit.
        max_directories: usize,
    },
    /// Discovery has recognized too many components.
    #[error(
        "component discovery exceeded its maximum of {max_components} recognized components at `{path}`"
    )]
    ComponentDiscoveryComponentLimitExceeded {
        /// Component that would exceed the limit.
        path: PathBuf,
        /// Configured component limit.
        max_components: usize,
    },
    /// A directory contains too many entries to inspect safely.
    #[error(
        "component discovery exceeded its maximum of {max_entries} entries in directory `{path}`"
    )]
    ComponentDiscoveryEntriesPerDirectoryExceeded {
        /// Directory whose entry count exceeds the limit.
        path: PathBuf,
        /// Configured entry limit.
        max_entries: usize,
    },
    /// A relative component path is too long to represent within the policy.
    #[error(
        "component discovery exceeded its maximum relative path length of {max_bytes} encoded bytes at `{path}`"
    )]
    ComponentDiscoveryRelativePathTooLong {
        /// Path whose relative representation is too long.
        path: PathBuf,
        /// Configured encoded-byte limit.
        max_bytes: usize,
    },
    /// A recognized component appears below an ordinary directory.
    #[error(
        "component `{path}` is below ordinary directory `{intermediate}`; every intermediate directory must be a component"
    )]
    ComponentDiscoveryHierarchyViolation {
        /// Relative path of the recognized descendant component.
        path: PathBuf,
        /// Relative path of the first ordinary intermediate directory.
        intermediate: PathBuf,
    },
    /// The project root does not exist or cannot be used as a directory.
    #[error("project root `{path}` must be a directory")]
    ProjectRootNotDirectory {
        /// Invalid project-root path.
        path: PathBuf,
    },
    /// Loading configuration would follow a symbolic-link project root.
    #[error(
        "refusing to load project configuration through link-like path `{path}` (symbolic link)"
    )]
    ProjectRootIsSymlink {
        /// Symbolic-link project-root path.
        path: PathBuf,
    },
    /// The required project-local configuration file is absent.
    #[error("Kvist project configuration `{path}` does not exist; run `kvist init` first")]
    ProjectConfigurationMissing {
        /// Missing configuration path.
        path: PathBuf,
    },
    /// No Kvist project marker was found at or above the current directory.
    #[error(
        "not inside a Kvist project: no {PROJECT_MARKER} found at or above `{searched_from}`\n\n\
         hint: run `kvist init <DIR>` to create a project, or pass an explicit PROJECT_DIR"
    )]
    NotInProject {
        /// Directory where the upward search started.
        searched_from: PathBuf,
    },
    /// The current directory is not at or below the resolved project root.
    #[error(
        "current directory `{cwd}` is not inside the Kvist project `{project_dir}`\n\n\
         hint: cd into a component (see `kvist tree`), or pass an explicit COMPONENT_DIR"
    )]
    ComponentNotInsideProject {
        /// The current working directory.
        cwd: PathBuf,
        /// The resolved project root.
        project_dir: PathBuf,
    },
    /// The current directory is not inside any discovered component.
    #[error(
        "current directory `{cwd}` is not inside any Kvist component of project `{project_dir}`\n\n\
         hint: cd into a component ({known}), or pass an explicit COMPONENT_DIR"
    )]
    ComponentNotResolvable {
        /// The current working directory.
        cwd: PathBuf,
        /// The resolved project root.
        project_dir: PathBuf,
        /// Discovered component paths, comma-joined for the hint.
        known: String,
    },
    /// The project-local configuration is not a regular file.
    #[error("Kvist project configuration `{path}` must be a regular file")]
    ProjectConfigurationNotFile {
        /// Invalid configuration path.
        path: PathBuf,
    },
    /// Loading configuration would follow a symbolic link.
    #[error(
        "refusing to load project configuration through link-like path `{path}` (symbolic link)"
    )]
    ProjectConfigurationIsSymlink {
        /// Symbolic-link configuration path.
        path: PathBuf,
    },
    /// The configuration exceeds the bounded parsing limit.
    #[error("Kvist project configuration `{path}` exceeds the {max_bytes}-byte limit")]
    ProjectConfigurationTooLarge {
        /// Oversized configuration path.
        path: PathBuf,
        /// Maximum permitted configuration size.
        max_bytes: u64,
    },
    /// The configuration cannot be parsed or violates its schema.
    #[error("invalid Kvist project configuration `{path}`: {reason}")]
    InvalidProjectConfiguration {
        /// Invalid configuration path.
        path: PathBuf,
        /// Actionable schema or parsing diagnostic.
        reason: String,
    },
    /// The model name for a role is not defined in the model list.
    #[error(
        "invalid {role:?} model selection: `{model_name}` is not valid.\n\nAvailable models:\n{available}"
    )]
    InvalidModelSelection {
        /// The model name that was selected.
        model_name: String,
        /// The role (architect or developer) for which the model was selected.
        role: Role,
        /// Available model names for this role.
        available: String,
    },
    /// The local model gateway never accepted a connection for an agent turn.
    #[error(
        "could not reach the local model gateway at `{endpoint}`: {reason}\n\n\n\
         Make sure the model server (for example llama-server) is running and\
         listening on `{endpoint}`, then retry the task"
    )]
    LocalModelGatewayUnreachable {
        /// Numeric loopback endpoint the agent tried to reach,
        /// for example `http://127.0.0.1:9931`.
        endpoint: String,
        /// Underlying connection diagnostic from the operating system.
        reason: String,
    },
    /// A model request stopped without replaying any task effects.
    #[error("{reason}: {source}")]
    AgentModelRequestFailed {
        /// Phase, selected endpoint/model and exhausted bound.
        reason: String,
        /// The last provider or transport failure.
        #[source]
        source: sav::Error,
    },
    /// The selected model cannot supply the working context required for a role run.
    #[error(
        "model `{model}` at `{endpoint}` has an effective context of {limit} tokens ({provenance}); \
         role execution requires at least {minimum}. Increase the serving window or select a suitable profile"
    )]
    AgentContextTooSmall {
        model: String,
        endpoint: String,
        limit: usize,
        provenance: &'static str,
        minimum: usize,
    },
    /// Required run evidence could not be completed; effects are retained.
    #[error("could not complete required agent evidence: {reason}")]
    AgentEvidenceFailed {
        /// Execution failure, if any, plus the failed evidence operations.
        reason: String,
    },
    /// A read-only review was cancelled and its diagnostics closed successfully.
    #[error("independent review cancelled; diagnostics: {log}", log = .log.display())]
    ReviewCancelled {
        /// Retained attempt log.
        log: PathBuf,
    },
    /// A task was interrupted and retains its in-progress recovery fence.
    #[error("task `{task_id}` cancelled: {reason}")]
    TaskRunCancelled {
        /// Public task identifier.
        task_id: String,
        /// Retained attempt and explicit recovery guidance.
        reason: String,
    },
    /// A review returned unusable report content, independently of evidence persistence.
    #[error("review phase `{phase}` rejected the report: {reason}")]
    ReviewReportInvalid {
        /// Name of the review or advisory phase.
        phase: &'static str,
        /// Exact report validation failure.
        reason: String,
    },
    /// Required evidence for an independent comparison could not be obtained.
    #[error("verification hold: {reason}")]
    ReviewVerificationHold {
        /// Actionable reason to retry verification rather than request arbitration.
        reason: String,
    },
    /// The selected agent model command does not target a local model gateway.
    ///
    /// The supervised task path performs the model turn on the host against a
    /// numeric loopback gateway only; any other command is refused rather than
    /// executed, so no agent command ever runs outside the effect sandbox.
    #[error(
        "agent model `{model_name}` does not target a numeric loopback model gateway: {reason}\n\n\
         The supervised task path performs the model turn on the host against a\
         local gateway only. Configure the profile command to target a local\
         endpoint (see kvist.toml.example), then retry the task"
    )]
    AgentCommandNotModelGateway {
        /// The model whose command was rejected.
        model_name: String,
        /// What was missing from the command, for example the loopback endpoint.
        reason: String,
    },
    /// The configuration schema version is unsupported.
    #[error(
        "unsupported Kvist project configuration version {version} in `{path}`; \
         this binary supports version {supported_version}"
    )]
    UnsupportedProjectConfigurationVersion {
        /// Configuration path.
        path: PathBuf,
        /// Version read from the configuration.
        version: i64,
        /// Version supported by this binary.
        supported_version: i64,
    },
    /// A component target is not a real directory.
    #[error("component directory `{path}` must be a directory")]
    ComponentDirectoryNotDirectory {
        /// Invalid component-directory path.
        path: PathBuf,
    },
    /// Component-document generation would follow a component-directory symlink.
    #[error(
        "refusing to create component documents through link-like path `{path}` (symbolic link)"
    )]
    ComponentDirectoryIsSymlink {
        /// Symbolic-link component-directory path.
        path: PathBuf,
    },
    /// A component intent document already exists and must not be overwritten.
    #[error(
        "component document `{path}` already exists; edit it or remove it explicitly before retrying"
    )]
    ComponentDocumentAlreadyExists {
        /// Existing document path.
        path: PathBuf,
    },
    /// A checked-in component-document template violates its own structure.
    #[error("generated {document} template is invalid: {diagnostics}")]
    GeneratedComponentDocumentInvalid {
        /// Template filename.
        document: &'static str,
        /// Rendered validation diagnostics.
        diagnostics: String,
    },
    /// A component intent document failed validation.
    #[error("component document `{path}` is invalid:\n{diagnostics}")]
    ComponentDocumentValidationFailed {
        /// Invalid document path.
        path: PathBuf,
        /// Line-aware validation diagnostics.
        diagnostics: String,
    },
    /// A command requested JSON output and failed with a structured response.
    #[error("{output}")]
    JsonCommandFailure {
        /// Complete JSON object written without a plain-text error prefix.
        output: String,
    },
    /// A human Markdown failure report (e.g. `validate` findings) that
    /// belongs on stderr verbatim, not encoded as JSON. Only used when
    /// `--json` was not requested.
    #[error("{output}")]
    HumanReport {
        /// Complete Markdown report written to stderr.
        output: String,
    },
    /// A command-boundary response addressed to a JSON consumer.
    #[error("{source}")]
    JsonResponse {
        /// Preserve the underlying error and its exit status.
        source: Box<Self>,
        /// Whether a shell host owns stdout for both successes and failures.
        shell: bool,
    },
    /// A component intent document is not a regular file.
    #[error("component document `{path}` must be a regular file")]
    ComponentDocumentNotFile {
        /// Invalid document path.
        path: PathBuf,
    },
    /// Validation would follow a symbolic-link component document.
    #[error(
        "refusing to validate component document through link-like path `{path}` (symbolic link)"
    )]
    ComponentDocumentIsSymlink {
        /// Symbolic-link document path.
        path: PathBuf,
    },
    /// A component intent document exceeds the bounded parsing limit.
    #[error("component document `{path}` exceeds the {max_bytes}-byte limit")]
    ComponentDocumentTooLarge {
        /// Oversized document path.
        path: PathBuf,
        /// Maximum permitted document size.
        max_bytes: u64,
    },
    /// A task command requires a normal component-root-relative path.
    #[error(
        "component directory `{path}` must be `.` or a normal path relative to the configured component root"
    )]
    TaskComponentPathInvalid {
        /// User-supplied component path.
        path: PathBuf,
    },
    /// A Git commit creation or isolated index update failed.
    #[error("VCS commit automation failed: {reason}")]
    VcsCommitFailed {
        /// A descriptive failure reason.
        reason: String,
    },
    /// An authenticated shelf cannot use the current execution inputs.
    #[error("detached task shelf needs reconciliation: {reason}")]
    DetachedShelfNeedsReconciliation {
        /// Why the prior projection cannot be replayed automatically.
        reason: String,
    },
    /// A private phase was committed independently of its guarded landing.
    #[error("detached shelf publication conflict: {reason}")]
    DetachedShelfPublicationConflict {
        /// The conflicting committed phase.
        reason: String,
    },
    /// The acceptance ref advanced, but index publication did not finish normally.
    #[error(
        "acceptance commit {commit} is already published; Git index synchronization did not finish normally: {reason}. Inspect `git diff --cached` and `git diff HEAD`; reconcile only the accepted index entries before starting work. Do not create another acceptance commit"
    )]
    AcceptanceIndexIncomplete {
        /// Published commit.
        commit: String,
        /// Why the index update could not be confirmed.
        reason: String,
    },
    /// A task command can only run from a complete current project.
    #[error(
        "cannot run task command because project `{project_dir}` is not current (state: {state})\n\n\
         hint: run `kvist doctor {project_dir}` to see what needs attention"
    )]
    TaskProjectNotCurrent {
        /// Current project root.
        project_dir: PathBuf,
        /// Inspected project state.
        state: String,
    },
    /// The requested directory is not a discovered current component.
    #[error("component `{component}` is {state}\n\nhint: {hint}")]
    TaskComponentNotCurrent {
        /// Component-root-relative component path.
        component: PathBuf,
        /// Inspected component state or absence.
        state: String,
        /// Concrete next step for this state.
        hint: String,
    },
    /// Task mutation and selection require every durable artifact to be tracked.
    #[error(
        "cannot run task command because durable artifacts are not completely VCS tracked: {details}"
    )]
    TaskVcsNotCurrent {
        /// The durable artifacts needing attention with their tracking state,
        /// or the inspection diagnostic when no artifacts were inspected.
        details: String,
    },
    /// A task queue unexpectedly changed after component revalidation.
    #[error("cannot use TODO queue `{path}` after revalidation: {reason}")]
    TaskQueueUnavailable {
        /// Queue path.
        path: PathBuf,
        /// Read or validation failure.
        reason: String,
    },
    /// Another writer or an explicitly retained stale lock owns the component.
    #[error(
        "cannot transition task `{task_id}` because component lock `{path}` already exists; the component is locked. If this is a stale lock from a previous crash, run `kvist task unlock <COMPONENT_DIR>` to clear it. Inspect the owner and remove it explicitly only when no writer is active"
    )]
    TaskLockExists {
        /// Existing lock path.
        path: PathBuf,
        /// Target task.
        task_id: String,
    },
    /// A requested task is not in the selected component queue.
    #[error(
        "task `{task_id}` does not exist in component `{component}`\n\n\
         hint: run `kvist task next {component}` to see the ready task, or `kvist status` for the full queue"
    )]
    TaskNotFound {
        /// Component-root-relative component path.
        component: PathBuf,
        /// Requested task ID.
        task_id: String,
    },
    /// A task is not eligible to start work.
    #[error("task `{task_id}` is not ready: {reason}")]
    TaskNotReady {
        /// Requested task ID.
        task_id: String,
        /// Blocking condition.
        reason: String,
    },
    /// Item checkpointing cannot attribute an unfinished phase to a delivery item.
    #[error(
        "unfinished task `{task_id}` has no delivery item for item checkpointing; assign it to a delivery lifecycle in TODOS.yaml, or explicitly change and reapprove the checkpoint policy"
    )]
    UnassignedCheckpointItem {
        /// Unassigned phase ID.
        task_id: String,
    },
    /// No task in the selected component queue is ready to run.
    #[error(
        "no ready tasks in the queue for component `{component}`\n\n\
         hint: run `kvist status` to see why tasks are blocked, `kvist task next {component}` to re-check readiness, or pass an explicit TASK_ID"
    )]
    NoReadyTasks {
        /// Component-root-relative component path.
        component: PathBuf,
    },
    /// A task failed; the diagnostic describes its persisted disposition.
    #[error("task `{task_id}` failed: {reason}")]
    TaskRunFailed {
        /// The task that failed.
        task_id: String,
        /// Bounded, redacted failure diagnostic.
        reason: String,
    },
    /// An isolated failure with a durably blocked task.
    #[error("task `{task_id}` failed: {reason}")]
    TaskLocallyBlocked {
        /// The blocked task.
        task_id: String,
        /// Bounded, redacted failure diagnostic.
        reason: String,
    },
    /// Dispatch was deferred before preparing an attempt.
    #[error("task `{task_id}` deferred until the next run: {reason}")]
    TaskDeferred {
        /// The deferred task.
        task_id: String,
        /// Bounded, redacted failure and recovery detail.
        reason: String,
    },
    /// A pending task could not obtain useful architect guidance.
    #[error("task `{task_id}` deferred until the next run: {reason}")]
    TaskRefinementDeferred {
        /// The deferred task.
        task_id: String,
        /// Bounded, redacted failure and recovery detail.
        reason: String,
    },
    /// An execution attempt was reconciled back to pending.
    #[error("task `{task_id}` deferred after a reconciled attempt: {reason}")]
    TaskAttemptDeferred {
        /// The deferred task.
        task_id: String,
        /// Bounded, redacted failure and recovery detail.
        reason: String,
        /// Whether to send the task back to the architect.
        refinement: Option<RefinementReferral>,
    },
    /// An authenticated retained run cannot adopt the current definitions.
    #[error(
        "cannot resume `{component}`: task definitions changed during continuous work; run `{recovery}` to preview recovery of {ledger}, then approve the proposed action. If no checkpoint is prepared, use `{recovery} --keep-work` to preview preserving current files in a replacement run"
    )]
    ContinuousDefinitionMismatch {
        /// Component-root-relative component path.
        component: PathBuf,
        /// Retained ledger path.
        ledger: PathBuf,
        /// Exact read-only recovery command.
        recovery: String,
    },
    /// Retained run recovery could not safely proceed.
    #[error("cannot recover retained run at {}: {reason}", path.display())]
    RunRecoveryFailed {
        /// Ledger or archive that requires attention.
        path: PathBuf,
        /// Explanation and, when available, the next safe recovery step.
        reason: String,
    },
    /// Admission failed within a component, without starting task execution.
    #[error("{source}")]
    ContinuousComponentFenced {
        /// Local admission failure.
        #[source]
        source: Box<KvistError>,
    },
    /// The worktree or index differs from the baseline inside a checkpoint scope.
    #[error("VCS commit automation failed: continuous checkpoint: {reason}")]
    DirtyCheckpointScope {
        /// Details of the local overlap.
        reason: String,
    },
    /// Strict detached task dispatch needs a clean publishing checkout.
    #[error(
        "task dispatch requires a clean publishing checkout: {reason}. Review the paths and commit intended changes or set drafts aside in a separate worktree. This check does not modify files"
    )]
    TaskCheckoutDirty {
        /// Bounded path list or inspection failure.
        reason: String,
    },
    /// A task requires verification but the test-command policy has changed or is not approved.
    #[error(
        "unapproved test-command policy has changed or has not been approved. Run `kvist task approve-policy` to approve it. Current hash: {current_hash}, expected: {expected_hash:?}"
    )]
    UnapprovedTestPolicy {
        /// Canonical hash of the current test-command policy.
        current_hash: String,
        /// Canonical hash of the expected/previously approved test-command policy.
        expected_hash: Option<String>,
    },
    /// The complete execution policy has not been explicitly approved.
    #[error(
        "unapproved execution policy: {reason}. Run `kvist task approve-policy` after reviewing the effective agent, sandbox, runner, and test configuration"
    )]
    UnapprovedExecutionPolicy {
        /// Specific missing, malformed, or changed execution input.
        reason: String,
    },
    /// The interactive operator did not approve the current execution policy.
    #[error("task run cancelled; execution policy was not approved")]
    TaskRunApprovalDeclined,
    /// The displayed policy or handoffs no longer match live inputs.
    #[error(
        "execution policy or verification handoffs changed while awaiting confirmation; start `kvist task run` again to review the new inputs"
    )]
    TaskRunApprovalChanged,
    /// A test command is missing for a component requiring verification.
    #[error(
        "missing test-command policy for component `{component}`. Please define a command for it in `kvist.toml` under `[test_policy]` and approve it"
    )]
    MissingTestCommand {
        /// Component path requiring verification.
        component: String,
    },
    /// A state-machine transition or reason violates the task command contract.
    #[error("cannot transition task `{task_id}` from {from} to {to}: {reason}")]
    TaskTransitionInvalid {
        /// Target task.
        task_id: String,
        /// Existing status.
        from: String,
        /// Requested status.
        to: String,
        /// Contract violation.
        reason: String,
    },
    /// The system clock could not provide a UTC timestamp for a transition.
    #[error("cannot determine the current UTC timestamp for a task transition: {source}")]
    TaskClock {
        /// Underlying clock error.
        #[source]
        source: std::time::SystemTimeError,
    },
    /// A filesystem operation failed.
    #[error("cannot {operation} `{path}`: {source}")]
    Io {
        /// Filesystem operation being attempted.
        operation: &'static str,
        /// Path associated with the failure.
        path: PathBuf,
        /// Underlying I/O failure.
        #[source]
        source: io::Error,
    },
    /// An untrusted model tool intent failed brokered-authoring validation or
    /// authorization (ADR-0009). The intent is dropped and recorded; it never
    /// becomes a sandbox effect.
    #[error(
        "model tool intent `{call_id}` (tool `{tool}`) was rejected during authoring: {reason}"
    )]
    InvalidAuthoringIntent {
        /// Turn-local call identity of the rejected intent.
        call_id: String,
        /// Model-selected tool name that was rejected.
        tool: String,
        /// Human-readable reason the intent was not authorized.
        reason: String,
    },
    /// An authorized authoring effect could not be staged or applied.
    ///
    /// This covers staging failures on the host (serialization, raw-intent
    /// inconsistency) and in-sandbox application failures (identity mismatch,
    /// symbolic-link destination, destination drift since authorization). The
    /// effect is never applied; the turn fails closed and the reason is
    /// recorded as evidence.
    #[error("authoring effect `{call_id}` failed: {reason}")]
    AuthoringEffectFailed {
        /// Turn-local call identity of the failed effect.
        call_id: String,
        /// Human-readable, non-secret reason the effect was not applied.
        reason: String,
    },
    /// A model-proposed dependency cannot be fulfilled with protected task authority.
    #[error("protected dependency provisioning refused: {reason}; host fallback is disabled")]
    ProtectedDependencyUnsupported {
        /// Explanation and the requested identities, when available.
        reason: String,
    },
    /// Vendored dependency material is not provisioned or cannot be used to
    /// build offline (ADR-0011). Covers a missing vendored directory, a cargo
    /// toolchain that is absent when provisioning is required, or a broken
    /// vendoring configuration.
    #[error("offline vendoring is not available for `{path}`: {reason}")]
    VendoringUnavailable {
        /// Project directory the vendoring operation targets.
        path: String,
        /// Human-readable, non-secret reason vendoring cannot proceed.
        reason: String,
    },
    /// A locked project cannot build offline because one or more registry
    /// dependencies are not present in the vendored directory (ADR-0011).
    #[error(
        "project `{path}` cannot build offline; {count} dependency(ies) are missing from the vendored registry: {missing}"
    )]
    VendoringIncomplete {
        /// Project directory that is missing vendored material.
        path: String,
        /// Count of registry dependencies not found in the vendored layout.
        count: usize,
        /// Human-readable list of the missing `name-version` dependencies.
        missing: String,
    },
    /// The recorded vendoring manifest no longer matches the current lockfile
    /// (ADR-0011). The lockfile changed since vendoring, so a fresh vendoring
    /// pass is required before an offline build is trusted.
    #[error(
        "offline vendoring is stale for `{path}`: lockfile digest `{current}` no longer matches the vendored digest `{expected}`"
    )]
    VendoringStale {
        /// Project directory whose lockfile drifted from the vendored material.
        path: String,
        /// Current lockfile digest.
        current: String,
        /// Digest recorded by the vendoring manifest.
        expected: String,
    },
    /// The pinned Rust toolchain cannot be resolved, provisioned, or verified
    /// (ADR-0012). Covers a malformed pin, an absent pinned toolchain, and a
    /// recorded manifest that no longer matches the on-disk toolchain.
    #[error("Rust toolchain is not available for `{path}`: {reason}")]
    ToolchainUnavailable {
        /// Project directory the toolchain operation targets.
        path: String,
        /// Human-readable, non-secret reason the toolchain cannot proceed.
        reason: String,
    },
    /// A shared prerequisite for the protected Rust quality pipeline failed.
    #[error("Rust verification is not ready: {source}")]
    RustVerificationNotReady {
        /// The underlying provisioning or offline admission error.
        source: Box<Self>,
    },
}

impl From<roetter::Error> for KvistError {
    fn from(error: roetter::Error) -> Self {
        match error {
            roetter::Error::VendoringUnavailable { path, reason } => {
                Self::VendoringUnavailable { path, reason }
            }
            roetter::Error::VendoringIncomplete {
                path,
                count,
                missing,
            } => Self::VendoringIncomplete {
                path,
                count,
                missing,
            },
            roetter::Error::VendoringStale {
                path,
                current,
                expected,
            } => Self::VendoringStale {
                path,
                current,
                expected,
            },
            roetter::Error::Io {
                operation,
                path,
                source,
            } => Self::Io {
                operation,
                path,
                source,
            },
            roetter::Error::Cancelled => Self::Sav(sav::Error::Cancelled),
            error => Self::VendoringUnavailable {
                path: "<dependencies>".into(),
                reason: error.to_string(),
            },
        }
    }
}

/// Result type used by Kvist's domain and command layers.
pub type Result<T> = std::result::Result<T, KvistError>;

impl KvistError {
    pub(crate) fn is_authoring_pre_dispatch_failure(&self) -> bool {
        matches!(
            self,
            Self::AuthoringCargoContextUnavailable { .. }
                | Self::AuthoringContractRequestUnavailable { .. }
                | Self::AuthoringSandboxRequestRejected { .. }
        )
    }

    /// Returns the process exit status associated with this error.
    pub fn exit_code(&self) -> u8 {
        match self {
            Self::FormaViolation { .. } => 5,
            Self::ArgumentParsing(error) => error.exit_code() as u8,
            Self::JsonResponse { source, .. } => source.exit_code(),
            _ => 1,
        }
    }

    pub(crate) fn response(&self) -> serde_json::Value {
        use clap::error::ErrorKind;
        use serde_json::json;

        match self {
            Self::ArgumentParsing(error) if error.kind() == ErrorKind::DisplayHelp => {
                json!({"status": "success", "command": "help", "usage": error.to_string()})
            }
            Self::ArgumentParsing(error) if error.kind() == ErrorKind::DisplayVersion => {
                json!({"status": "success", "command": "version", "version": env!("CARGO_PKG_VERSION")})
            }
            Self::ArgumentParsing(error) => {
                json!({"status": "error", "kind": "arguments", "usage": error.to_string()})
            }
            Self::JsonCommandFailure { output } => match serde_json::from_str(output) {
                Ok(value) => value,
                Err(error) => json!({
                    "status": "error", "error": format!("could not encode command failure: {error}")
                }),
            },
            Self::HumanReport { output } => json!({
                "status": "error", "error": output.lines().next().unwrap_or("").trim(),
            }),
            Self::JsonResponse { source, .. } => source.response(),
            _ => json!({"status": "error", "error": self.to_string()}),
        }
    }

    /// Writes this error using the parser's output policy when applicable.
    pub fn print(&self) -> io::Result<()> {
        match self {
            Self::JsonResponse { source, shell } => {
                let response = source.response();
                if *shell || source.exit_code() == 0 {
                    writeln!(io::stdout().lock(), "{response}")
                } else {
                    writeln!(io::stderr().lock(), "{response}")
                }
            }
            Self::ArgumentParsing(error) => {
                if error.use_stderr() {
                    blad::presentation::StderrLog.write_all(error.to_string().as_bytes())
                } else {
                    blad::presentation::write_stdout_text(&error.to_string())
                }
            }
            Self::JsonCommandFailure { output } => {
                // The explicit JSON path wraps this variant in JsonResponse.
                // Here it is a full human failure report, not a protocol record.
                let mut rendered = Vec::new();
                blad::MarkdownRenderer::with_options(blad::RenderOptions {
                    yaml_markdown_fields: crate::bark::response::markdown_fields(),
                    ..blad::RenderOptions::plain()
                })
                .render_output(output, &mut rendered)?;
                blad::presentation::StderrLog.write_all(&rendered)
            }
            Self::HumanReport { output } => {
                blad::presentation::StderrLog.write_all(output.as_bytes())
            }
            _ => blad::presentation::write_stderr(format_args!("error: {self}")),
        }
    }
}
