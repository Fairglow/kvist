//! Versioned, durable task-queue parsing and semantic validation.

use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::path::{Component, Path};
use std::time::{SystemTime, SystemTimeError, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::artifacts::TODO_QUEUE_VERSION;

const MAX_TASK_ID_CHARS: usize = 64;
const MAX_TITLE_CHARS: usize = 120;
const MAX_DETAIL_CHARS: usize = 8192;
const SHA256_PREFIX: &str = "sha256:";
const SHA256_HEX_LENGTH: usize = 64;

/// A parsed version-1 component task queue.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskQueue {
    /// Schema version used to parse this durable queue.
    pub schema_version: u32,
    /// Component-level revision and revalidation evidence.
    pub component: ComponentState,
    /// Tasks in the explicit deterministic authoring order.
    pub tasks: Vec<Task>,
}

/// The intent-document revisions against which a component plan was reviewed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ComponentState {
    /// SHA-256 revision of this component's reviewed `REQUIREMENTS.md`.
    pub requirements_revision: String,
    /// SHA-256 revision of this component's reviewed `CONTRACT.md`.
    pub contract_revision: String,
    /// SHA-256 revision of this component's reviewed `DESIGN.md`.
    pub design_revision: String,
    /// Immediate-parent contract revision, or `null` for the root.
    pub parent_contract: Option<ParentContract>,
    /// Evidence that determines whether tasks may be selected.
    pub revalidation: Revalidation,
}

/// The only implicit upstream component contract allowed in a component context.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParentContract {
    /// Relative path to the immediate parent's consumer contract.
    pub path: String,
    /// SHA-256 revision reviewed by this queue.
    pub revision: String,
}

/// Current or stale revalidation evidence for a component plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Revalidation {
    /// Whether this plan is eligible for task selection.
    pub state: RevalidationState,
    /// Most recent time a revision comparison completed.
    pub checked_at: Timestamp,
    /// First time the current stale state was recorded.
    pub stale_since: Option<Timestamp>,
    /// Exact revision differences that require revalidation.
    pub causes: Vec<StalenessCause>,
}

/// Revalidation eligibility for the complete component plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RevalidationState {
    /// Reviewed intent documents still match recorded revisions.
    Current,
    /// A local intent document or immediate-parent contract changed.
    Stale,
}

/// Attributable evidence of an intent-document revision mismatch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StalenessCause {
    /// Which local document or parent contract changed.
    pub kind: StalenessCauseKind,
    /// Component-relative document path that was compared.
    pub path: String,
    /// Revision recorded when this queue was reviewed.
    pub expected_revision: String,
    /// Revision observed during later inspection.
    pub observed_revision: String,
}

/// Intent-document changes that can stale a component plan.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum StalenessCauseKind {
    /// The component's own requirements changed.
    ComponentRequirementsRevisionChanged,
    /// The component's own consumer contract changed.
    ComponentContractRevisionChanged,
    /// The component's own design changed.
    ComponentDesignRevisionChanged,
    /// The immediate parent's consumer contract changed.
    ParentContractRevisionChanged,
}

/// One actionable, traceable unit of component work.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Task {
    /// Stable, queue-local task identity.
    pub id: String,
    /// Stable public identity shared by the serial phases of a delivery task.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub item: Option<String>,
    /// One-line human-readable task label.
    pub title: String,
    /// Bounded description of the work to perform.
    pub description: String,
    /// Background or condition that made the task necessary.
    pub context: String,
    /// Architectural value or risk addressed by the task.
    pub purpose: String,
    /// Observable completion condition.
    pub expected_outcome: String,
    /// Exact Rust libtest cases which must run and pass.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub regression_tests: Vec<String>,
    /// Broker-readable local inputs required before protected authoring starts.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub required_read_paths: Vec<String>,
    /// Lifecycle role controlling execution and review ordering.
    pub kind: TaskKind,
    /// Durable workflow state.
    pub status: TaskStatus,
    /// Earlier queue-local tasks that must complete first.
    pub depends_on: Vec<String>,
    /// Requirement locators supplying traceable task intent.
    pub requirements: Vec<String>,
    /// Durable transition timestamps.
    pub timestamps: TaskTimestamps,
    /// Actionable blocker explanation when the task is blocked.
    pub blocked_reason: Option<String>,
    /// A fenced execution attempt that requires explicit recovery.
    #[serde(default)]
    pub recovery_state: Option<RecoveryState>,
    /// Stable acceptance identity, set on finalization.
    #[serde(default)]
    pub acceptance_id: Option<String>,
    /// Human disposition recorded at finalization.
    #[serde(default)]
    pub disposition: Option<FinalizeDispositionArgument>,
}

/// Explicit human disposition for a finalized task attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FinalizeDispositionArgument {
    /// The attempt succeeded and should be accepted.
    Accept,
    /// The attempt failed and should be blocked.
    Block,
    /// The attempt is not accepted and the task returns to pending; files are not rolled back.
    Reset,
}

/// Durable state for an attempt whose effects cannot be inferred.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecoveryState {
    /// The only recovery state supported by version-one queues.
    pub state: RecoveryStateKind,
    /// Stable identity of the fenced attempt.
    pub attempt_id: String,
    /// Bounded explanation of why the attempt is fenced.
    pub reason: String,
}

/// Recovery-state variants understood by the version-one queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RecoveryStateKind {
    /// Effects may be ambiguous and no ordinary transition may proceed.
    Fenced,
}

/// Mandatory lifecycle roles for an executable task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskKind {
    /// Creates or updates passing component-local verification.
    Test,
    /// Changes the component to meet its specified outcome, with white-box tests.
    Implementation,
    /// Independently tests the public contract from outside the component.
    ContractTest,
    /// Independently reviews source and tests for engineering quality.
    SourceReview,
    /// Independently examines security-relevant boundaries and invariants.
    SecurityAudit,
    /// Performs the clean-slate and source-blind compliance lifecycle.
    ComplianceReview,
}

/// The finite, durable states of a task.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TaskStatus {
    /// The task is defined but no attempt is active.
    Pending,
    /// One authorized attempt is active.
    InProgress,
    /// The task cannot progress until its recorded blocker is resolved. It is
    /// a decision point, not a dead end: analyze the blocker and options for
    /// dealing with it via `kvist decision`, or clear the blocker and reopen.
    Blocked,
    /// The task is paused pending a human decision and a subsequent
    /// re-review and acceptance of the updated intent; it is a controlled
    /// pause, not a failure.
    AwaitingDecision,
    /// The task achieved its expected outcome and retains its evidence.
    Completed,
}

impl TaskStatus {
    /// Every state in declaration order (deterministic enumeration for hints
    /// and reports).
    pub const fn all_states() -> [Self; 5] {
        [
            Self::Pending,
            Self::InProgress,
            Self::Blocked,
            Self::AwaitingDecision,
            Self::Completed,
        ]
    }

    /// Returns whether a durable state update may move from `self` to `next`.
    pub const fn can_transition_to(self, next: Self) -> bool {
        matches!(
            (self, next),
            (Self::Pending, Self::InProgress | Self::Blocked)
                | (
                    Self::InProgress,
                    Self::Pending | Self::Blocked | Self::Completed | Self::AwaitingDecision
                )
                | (Self::Blocked, Self::Pending | Self::InProgress)
                | (Self::AwaitingDecision, Self::Pending | Self::InProgress)
        )
    }
}

fn unix_seconds_to_rfc3339(seconds: u64) -> String {
    let day_seconds = 24 * 60 * 60;
    let days = seconds / day_seconds;
    let time = seconds % day_seconds;
    let (year, month, day) = civil_date_from_days(days);
    format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
        time / 3600,
        (time % 3600) / 60,
        time % 60
    )
}

fn civil_date_from_days(days_since_epoch: u64) -> (u64, u64, u64) {
    let days = days_since_epoch + 719_468;
    let era = days / 146_097;
    let day_of_era = days % 146_097;
    let year_of_era =
        (day_of_era - day_of_era / 1_460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let year = year_of_era + era * 400;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let month_prime = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month_prime + 2) / 5 + 1;
    let month = (month_prime as i64 + if month_prime < 10 { 3 } else { -9 }) as u64;
    (year + u64::from(month <= 2), month, day)
}

impl std::fmt::Display for Timestamp {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

/// Timestamps that make a task's state understandable without file metadata.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TaskTimestamps {
    /// Creation time, or a synthetic unknown epoch when `recovered` is true.
    pub created_at: Timestamp,
    /// Most recent durable update, or the initial unknown recovery sentinel.
    pub updated_at: Timestamp,
    /// Completion transition time; null may mean unknown on recovered completed tasks.
    pub completed_at: Option<Timestamp>,
    /// Original timestamp history is unknown; epoch recovery values are not facts.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub recovered: bool,
}

/// A canonical whole-second UTC RFC 3339 instant.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Timestamp(String);

impl Timestamp {
    pub(crate) fn default_instant() -> Self {
        Self("1970-01-01T00:00:00Z".to_owned())
    }

    pub(crate) fn now() -> std::result::Result<Self, SystemTimeError> {
        let seconds = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        Ok(Self(unix_seconds_to_rfc3339(seconds)))
    }

    pub(crate) fn validate(&self, field: &str) -> std::result::Result<(), TaskQueueError> {
        let value = self.0.as_bytes();
        if value.len() != 20
            || value[4] != b'-'
            || value[7] != b'-'
            || value[10] != b'T'
            || value[13] != b':'
            || value[16] != b':'
            || value[19] != b'Z'
            || !value
                .iter()
                .enumerate()
                .filter(|(index, _)| !matches!(index, 4 | 7 | 10 | 13 | 16 | 19))
                .all(|(_, byte)| byte.is_ascii_digit())
        {
            return Err(TaskQueueError::invalid(format!(
                "`{field}` must be a UTC RFC 3339 instant with whole seconds"
            )));
        }

        let year = decimal(value, 0, 4);
        let month = decimal(value, 5, 7);
        let day = decimal(value, 8, 10);
        let hour = decimal(value, 11, 13);
        let minute = decimal(value, 14, 16);
        let second = decimal(value, 17, 19);
        if year == 0
            || !(1..=12).contains(&month)
            || day == 0
            || day > days_in_month(year, month)
            || hour > 23
            || minute > 59
            || second > 59
        {
            return Err(TaskQueueError::invalid(format!(
                "`{field}` is not a real UTC calendar instant"
            )));
        }
        Ok(())
    }
}

/// A parser, validation, or serialization error for `TODOS.yaml`.
#[derive(Debug, Error)]
pub enum TaskQueueError {
    /// YAML does not conform to the typed version-1 shape.
    #[error("invalid TODO queue YAML: {0}")]
    Yaml(#[from] serde_yaml::Error),
    /// A well-formed queue declares a version this binary cannot use.
    #[error("unsupported TODO queue version {found}; this binary supports version {supported}")]
    UnsupportedVersion {
        /// Declared schema version.
        found: u32,
        /// Supported schema version.
        supported: u32,
    },
    /// A parsed queue violates its semantic contract.
    #[error("invalid TODO queue: {0}")]
    Invalid(String),
}

impl TaskQueueError {
    fn invalid(reason: impl Into<String>) -> Self {
        Self::Invalid(reason.into())
    }
}

/// Parses and fully validates a version-1 queue without reading the filesystem.
pub fn parse(contents: &str) -> std::result::Result<TaskQueue, TaskQueueError> {
    let queue = decode(contents)?;
    validate(&queue)?;
    tracing::trace!(
        tasks_count = queue.tasks.len(),
        "parsed and validated task queue"
    );
    Ok(queue)
}

/// Parses a version-1 queue without enforcing lexical sort and duplicate-free
/// order on task dependency and requirement lists. `kvist repair` uses it to
/// canonicalize a queue whose only defect is set ordering; every other
/// invariant is enforced exactly as by [`parse`].
pub fn parse_repairable(contents: &str) -> std::result::Result<TaskQueue, TaskQueueError> {
    let queue = decode(contents)?;
    validate_repairable(&queue)?;
    Ok(queue)
}

fn decode(contents: &str) -> std::result::Result<TaskQueue, TaskQueueError> {
    match serde_yaml::from_str(contents) {
        Ok(queue) => Ok(queue),
        Err(error) => {
            // A different schema can be missing fields required by the current one.
            let version: VersionProbe = serde_yaml::from_str(contents)?;
            if version.schema_version != TODO_QUEUE_VERSION {
                return Err(TaskQueueError::UnsupportedVersion {
                    found: version.schema_version,
                    supported: TODO_QUEUE_VERSION,
                });
            }
            Err(error.into())
        }
    }
}

/// Validates a parsed queue's schema-independent semantic invariants.
pub fn validate(queue: &TaskQueue) -> std::result::Result<(), TaskQueueError> {
    validate_with(queue, true)
}

/// Validates a parsed queue without enforcing set-list ordering, for repair.
pub fn validate_repairable(queue: &TaskQueue) -> std::result::Result<(), TaskQueueError> {
    validate_with(queue, false)
}

fn validate_with(
    queue: &TaskQueue,
    validate_set_order: bool,
) -> std::result::Result<(), TaskQueueError> {
    if queue.schema_version != TODO_QUEUE_VERSION {
        return Err(TaskQueueError::UnsupportedVersion {
            found: queue.schema_version,
            supported: TODO_QUEUE_VERSION,
        });
    }

    validate_component(&queue.component)?;
    validate_tasks(&queue.tasks, validate_set_order)
}

/// Sorts and deduplicates task dependencies, requirement locators, regression
/// tests and required read paths for a meaning-preserving repair rewrite.
pub fn normalize_set_lists(queue: &mut TaskQueue) {
    for task in &mut queue.tasks {
        task.depends_on.sort();
        task.depends_on.dedup();
        task.requirements.sort();
        task.requirements.dedup();
        task.regression_tests.sort();
        task.regression_tests.dedup();
        task.required_read_paths.sort();
        task.required_read_paths.dedup();
    }
}

/// Serializes a validated queue in its deterministic canonical YAML form.
pub fn serialize(queue: &TaskQueue) -> std::result::Result<String, TaskQueueError> {
    validate(queue)?;
    let mut output = format!("schema_version: {}\ncomponent:\n", queue.schema_version);
    append_component(&mut output, &queue.component, 2);
    output.push_str("tasks:");
    if queue.tasks.is_empty() {
        output.push_str(" []\n");
        return Ok(output);
    }
    output.push('\n');
    for task in &queue.tasks {
        append_task(&mut output, task);
    }
    Ok(output)
}

/// Returns the first task that is ready to run: `pending` with every recorded
/// dependency `completed`, in queue order.
///
/// This is the single definition of "next task" shared by the project
/// overview, the shell's runnable-task ordering, and task selection.
pub fn next_ready_task_id(tasks: &[Task]) -> Option<String> {
    ready_task_ids(tasks).into_iter().next()
}

impl Task {
    /// The ID accepted by user-facing commands.
    pub fn public_id(&self) -> &str {
        self.item.as_deref().unwrap_or(&self.id)
    }

    pub(crate) fn phase_label(&self) -> &'static str {
        match self.kind {
            TaskKind::Test => "tests",
            TaskKind::Implementation => "implementation",
            TaskKind::ContractTest => "public contract tests",
            TaskKind::SourceReview => "source review",
            TaskKind::SecurityAudit => "security audit",
            TaskKind::ComplianceReview => "compliance review",
        }
    }
}

impl TaskKind {
    pub(crate) fn is_review(self) -> bool {
        matches!(
            self,
            Self::SourceReview | Self::SecurityAudit | Self::ComplianceReview
        )
    }

    fn delivery_order(self) -> Option<u8> {
        match self {
            Self::Test => None,
            Self::Implementation => Some(0),
            Self::ContractTest => Some(1),
            Self::SourceReview => Some(2),
            Self::SecurityAudit => Some(3),
            Self::ComplianceReview => Some(4),
        }
    }
}

/// One visible row per task, in order of its first appearance in the queue.
pub(crate) fn current_phases(tasks: &[Task]) -> Vec<&Task> {
    let mut positions = BTreeMap::new();
    let mut phases: Vec<&Task> = Vec::new();
    for task in tasks {
        let next = phases.len();
        let position = *positions.entry(task.public_id()).or_insert(next);
        if position == next {
            phases.push(task);
        } else if phases[position].status == TaskStatus::Completed {
            phases[position] = task;
        }
    }
    phases
}

pub(crate) fn current_phase<'a>(tasks: &'a [Task], id: &str) -> Option<&'a Task> {
    current_phases(tasks)
        .into_iter()
        .find(|task| task.public_id() == id)
}

pub(crate) fn visible_status(task: &Task, status: &str) -> String {
    if task.item.is_some() && task.status != TaskStatus::Completed {
        format!("{status} in {}", task.phase_label())
    } else {
        status.to_owned()
    }
}

pub(crate) fn awaiting_decision_count(tasks: &[Task]) -> usize {
    current_phases(tasks)
        .into_iter()
        .filter(|task| task.status == TaskStatus::AwaitingDecision)
        .count()
}

/// Returns the IDs of every ready task in declared queue order: `pending` with
/// every recorded dependency `completed`. The first element, when present, is
/// exactly [`next_ready_task_id`]. This is the single ordering that the `tasks`
/// listing numbers and that a bare positive integer passed to `task run`
/// indexes, so the first listed task is always the next task.
pub fn ready_task_ids(tasks: &[Task]) -> Vec<String> {
    current_phases(tasks)
        .into_iter()
        .filter(|task| {
            task.status == TaskStatus::Pending
                && task.recovery_state.is_none()
                && dependencies_completed(task, tasks)
        })
        .map(|task| task.public_id().to_owned())
        .collect()
}

/// Returns whether every direct and transitive dependency of `task` exists and
/// is `completed`. A blocked task with a fully completed chain is ready to be
/// re-run (blocked → in-progress is legal), so this drives the "next command"
/// guidance rendered by status.
pub fn dependencies_completed(task: &Task, tasks: &[Task]) -> bool {
    let mut stack: Vec<&str> = task.depends_on.iter().map(|d| d.as_str()).collect();
    let mut visited = std::collections::BTreeSet::new();
    while let Some(dep) = stack.pop() {
        if !visited.insert(dep) {
            continue;
        }
        match tasks.iter().find(|other| other.id == dep) {
            Some(other) => {
                if other.status != TaskStatus::Completed {
                    return false;
                }
                stack.extend(other.depends_on.iter().map(|d| d.as_str()));
            }
            None => return false,
        }
    }
    true
}

/// Counts the direct and transitive dependencies of `task` that are not
/// completed (missing dependencies count as incomplete).
pub fn incomplete_dependency_count(task: &Task, tasks: &[Task]) -> usize {
    let mut stack: Vec<&str> = task.depends_on.iter().map(|d| d.as_str()).collect();
    let mut visited = std::collections::BTreeSet::new();
    let mut incomplete = 0usize;
    while let Some(dep) = stack.pop() {
        if !visited.insert(dep) {
            continue;
        }
        match tasks.iter().find(|other| other.id == dep) {
            Some(other) => {
                if other.status != TaskStatus::Completed {
                    incomplete += 1;
                }
                stack.extend(other.depends_on.iter().map(|d| d.as_str()));
            }
            None => incomplete += 1,
        }
    }
    incomplete
}

fn append_component(output: &mut String, component: &ComponentState, indentation: usize) {
    line(
        output,
        indentation,
        &format!(
            "requirements_revision: {}",
            yaml_string(&component.requirements_revision)
        ),
    );
    line(
        output,
        indentation,
        &format!(
            "contract_revision: {}",
            yaml_string(&component.contract_revision)
        ),
    );
    line(
        output,
        indentation,
        &format!(
            "design_revision: {}",
            yaml_string(&component.design_revision)
        ),
    );
    match &component.parent_contract {
        Some(parent) => {
            line(output, indentation, "parent_contract:");
            line(
                output,
                indentation + 2,
                &format!("path: {}", yaml_string(&parent.path)),
            );
            line(
                output,
                indentation + 2,
                &format!("revision: {}", yaml_string(&parent.revision)),
            );
        }
        None => line(output, indentation, "parent_contract: null"),
    }
    line(output, indentation, "revalidation:");
    line(
        output,
        indentation + 2,
        &format!(
            "state: {}",
            revalidation_state_name(component.revalidation.state)
        ),
    );
    line(
        output,
        indentation + 2,
        &format!(
            "checked_at: {}",
            yaml_string(&component.revalidation.checked_at.0)
        ),
    );
    match &component.revalidation.stale_since {
        Some(timestamp) => line(
            output,
            indentation + 2,
            &format!("stale_since: {}", yaml_string(&timestamp.0)),
        ),
        None => line(output, indentation + 2, "stale_since: null"),
    }
    if component.revalidation.causes.is_empty() {
        line(output, indentation + 2, "causes: []");
    } else {
        line(output, indentation + 2, "causes:");
        for cause in &component.revalidation.causes {
            line(
                output,
                indentation + 4,
                &format!("- kind: {}", staleness_cause_kind_name(cause.kind)),
            );
            line(
                output,
                indentation + 6,
                &format!("path: {}", yaml_string(&cause.path)),
            );
            line(
                output,
                indentation + 6,
                &format!(
                    "expected_revision: {}",
                    yaml_string(&cause.expected_revision)
                ),
            );
            line(
                output,
                indentation + 6,
                &format!(
                    "observed_revision: {}",
                    yaml_string(&cause.observed_revision)
                ),
            );
        }
    }
}

fn append_task(output: &mut String, task: &Task) {
    line(output, 2, &format!("- id: {}", yaml_string(&task.id)));
    if let Some(item) = &task.item {
        line(output, 4, &format!("item: {}", yaml_string(item)));
    }
    for (field, value) in [
        ("title", &task.title),
        ("description", &task.description),
        ("context", &task.context),
        ("purpose", &task.purpose),
        ("expected_outcome", &task.expected_outcome),
    ] {
        line(output, 4, &format!("{field}: {}", yaml_string(value)));
    }
    line(output, 4, &format!("kind: {}", task_kind_name(task.kind)));
    line(
        output,
        4,
        &format!("status: {}", task_status_name(task.status)),
    );
    append_string_list(output, 4, "depends_on", &task.depends_on);
    append_string_list(output, 4, "requirements", &task.requirements);
    if !task.regression_tests.is_empty() {
        append_string_list(output, 4, "regression_tests", &task.regression_tests);
    }
    if !task.required_read_paths.is_empty() {
        append_string_list(output, 4, "required_read_paths", &task.required_read_paths);
    }
    line(output, 4, "timestamps:");
    line(
        output,
        6,
        &format!("created_at: {}", yaml_string(&task.timestamps.created_at.0)),
    );
    line(
        output,
        6,
        &format!("updated_at: {}", yaml_string(&task.timestamps.updated_at.0)),
    );
    match &task.timestamps.completed_at {
        Some(timestamp) => line(
            output,
            6,
            &format!("completed_at: {}", yaml_string(&timestamp.0)),
        ),
        None => line(output, 6, "completed_at: null"),
    }
    if task.timestamps.recovered {
        line(output, 6, "recovered: true");
    }
    match &task.blocked_reason {
        Some(reason) => line(
            output,
            4,
            &format!("blocked_reason: {}", yaml_string(reason)),
        ),
        None => line(output, 4, "blocked_reason: null"),
    }
    match &task.recovery_state {
        Some(recovery) => {
            line(output, 4, "recovery_state:");
            line(
                output,
                6,
                &format!("state: {}", recovery_state_name(recovery.state)),
            );
            line(
                output,
                6,
                &format!("attempt_id: {}", yaml_string(&recovery.attempt_id)),
            );
            line(
                output,
                6,
                &format!("reason: {}", yaml_string(&recovery.reason)),
            );
        }
        None => line(output, 4, "recovery_state: null"),
    }
    if let Some(acceptance_id) = &task.acceptance_id {
        line(
            output,
            4,
            &format!("acceptance_id: {}", yaml_string(acceptance_id)),
        );
    }
    if let Some(disposition) = task.disposition {
        let name = match disposition {
            FinalizeDispositionArgument::Accept => "accept",
            FinalizeDispositionArgument::Block => "block",
            FinalizeDispositionArgument::Reset => "reset",
        };
        line(output, 4, &format!("disposition: {name}"));
    }
}

fn recovery_state_name(state: RecoveryStateKind) -> &'static str {
    match state {
        RecoveryStateKind::Fenced => "fenced",
    }
}

fn append_string_list(output: &mut String, indentation: usize, field: &str, values: &[String]) {
    if values.is_empty() {
        line(output, indentation, &format!("{field}: []"));
        return;
    }
    line(output, indentation, &format!("{field}:"));
    for value in values {
        line(
            output,
            indentation + 2,
            &format!("- {}", yaml_string(value)),
        );
    }
}

fn line(output: &mut String, indentation: usize, contents: &str) {
    output.push_str(&" ".repeat(indentation));
    output.push_str(contents);
    output.push('\n');
}

fn yaml_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for character in value.chars() {
        match character {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\0'..='\u{1f}' => {
                use std::fmt::Write;

                let _ = write!(escaped, "\\u{:04x}", character as u32);
            }
            _ => escaped.push(character),
        }
    }
    escaped.push('"');
    escaped
}

pub(crate) fn validate_component(
    component: &ComponentState,
) -> std::result::Result<(), TaskQueueError> {
    validate_revision(
        &component.requirements_revision,
        "component.requirements_revision",
    )?;
    validate_revision(&component.contract_revision, "component.contract_revision")?;
    validate_revision(&component.design_revision, "component.design_revision")?;
    if let Some(parent) = &component.parent_contract {
        if !is_parent_contract_path(&parent.path) {
            return Err(TaskQueueError::invalid(
                "`component.parent_contract.path` must contain one or more `..` segments followed by `CONTRACT.md`",
            ));
        }
        validate_revision(&parent.revision, "component.parent_contract.revision")?;
    }

    component
        .revalidation
        .checked_at
        .validate("component.revalidation.checked_at")?;
    match component.revalidation.state {
        RevalidationState::Current => {
            if component.revalidation.stale_since.is_some()
                || !component.revalidation.causes.is_empty()
            {
                return Err(TaskQueueError::invalid(
                    "current revalidation state requires `stale_since: null` and `causes: []`",
                ));
            }
        }
        RevalidationState::Stale => {
            let Some(stale_since) = &component.revalidation.stale_since else {
                return Err(TaskQueueError::invalid(
                    "stale revalidation state requires `stale_since`",
                ));
            };
            stale_since.validate("component.revalidation.stale_since")?;
            if stale_since > &component.revalidation.checked_at {
                return Err(TaskQueueError::invalid(
                    "`component.revalidation.stale_since` must not be later than `checked_at`",
                ));
            }
            if component.revalidation.causes.is_empty() {
                return Err(TaskQueueError::invalid(
                    "stale revalidation state requires at least one cause",
                ));
            }
        }
    }

    for (index, cause) in component.revalidation.causes.iter().enumerate() {
        let prefix = format!("component.revalidation.causes[{index}]");
        if cause.path.is_empty() {
            return Err(TaskQueueError::invalid(format!(
                "`{prefix}.path` must not be empty"
            )));
        }
        validate_revision(
            &cause.expected_revision,
            &format!("{prefix}.expected_revision"),
        )?;
        validate_revision(
            &cause.observed_revision,
            &format!("{prefix}.observed_revision"),
        )?;
        if cause.expected_revision == cause.observed_revision {
            return Err(TaskQueueError::invalid(format!(
                "`{prefix}` must record different expected and observed revisions"
            )));
        }
    }
    Ok(())
}

fn is_parent_contract_path(value: &str) -> bool {
    let mut components = Path::new(value).components().peekable();
    let mut parent_count = 0;
    while matches!(components.peek(), Some(Component::ParentDir)) {
        parent_count += 1;
        components.next();
    }
    parent_count > 0
        && matches!(
            components.next(),
            Some(Component::Normal(filename)) if filename == OsStr::new("CONTRACT.md")
        )
        && components.next().is_none()
}

fn validate_tasks(
    tasks: &[Task],
    validate_set_order: bool,
) -> std::result::Result<(), TaskQueueError> {
    let mut positions = BTreeMap::new();
    for (index, task) in tasks.iter().enumerate() {
        validate_task(task, validate_set_order)?;
        if positions.insert(task.id.as_str(), index).is_some() {
            return Err(TaskQueueError::invalid(format!(
                "duplicate task ID `{}`",
                task.id
            )));
        }
    }

    for task in tasks {
        for dependency in &task.depends_on {
            if dependency == &task.id {
                return Err(TaskQueueError::invalid(format!(
                    "task `{}` cannot depend on itself",
                    task.id
                )));
            }
            if !positions.contains_key(dependency.as_str()) {
                return Err(TaskQueueError::invalid(format!(
                    "task `{}` depends on unknown task `{dependency}`",
                    task.id
                )));
            }
        }
    }

    validate_acyclic(tasks, &positions)?;
    let mut previous_phases = BTreeMap::<&str, (&Task, u8)>::new();
    let mut unfinished_items = BTreeSet::new();
    for (index, task) in tasks.iter().enumerate() {
        for dependency in &task.depends_on {
            if positions[dependency.as_str()] >= index {
                return Err(TaskQueueError::invalid(format!(
                    "task `{}` must depend only on an earlier declared task",
                    task.id
                )));
            }
        }
        validate_lifecycle_dependencies(task, tasks, &positions)?;
        if let Some(item) = task.item.as_deref() {
            if positions
                .get(item)
                .is_some_and(|index| tasks[*index].public_id() != item)
            {
                return Err(TaskQueueError::invalid(format!(
                    "delivery task `{item}` collides with an internal phase ID"
                )));
            }
            let stage = task.kind.delivery_order().ok_or_else(|| {
                TaskQueueError::invalid(format!(
                    "phase `{}` of `{item}` has no delivery stage",
                    task.id
                ))
            })?;
            if task.status != TaskStatus::Completed {
                unfinished_items.insert(item);
            }
            if let Some((previous, before)) = previous_phases.insert(item, (task, stage)) {
                if stage < before || stage > before + 1 || (stage == before && stage > 1) {
                    return Err(TaskQueueError::invalid(format!(
                        "phase `{}` of `{item}` is out of lifecycle order",
                        task.id
                    )));
                }
                if !task.depends_on.contains(&previous.id) {
                    return Err(TaskQueueError::invalid(format!(
                        "phase `{}` of `{item}` must depend on its previous phase `{}`",
                        task.id, previous.id
                    )));
                }
            } else if stage > 1 {
                return Err(TaskQueueError::invalid(format!(
                    "delivery task `{item}` must start with implementation or public-contract tests",
                )));
            }
        }
    }
    for item in unfinished_items {
        if previous_phases[item].0.kind != TaskKind::ComplianceReview {
            return Err(TaskQueueError::invalid(format!(
                "unfinished delivery task `{item}` is missing its terminal compliance phase"
            )));
        }
    }
    Ok(())
}

pub(crate) fn validate_task(
    task: &Task,
    validate_set_order: bool,
) -> std::result::Result<(), TaskQueueError> {
    if let Some(item) = task.item.as_deref()
        && !valid_task_id(item)
    {
        return Err(TaskQueueError::invalid(format!(
            "invalid delivery task ID `{item}`"
        )));
    }
    if !valid_task_id(&task.id) {
        return Err(TaskQueueError::invalid(format!(
            "task ID `{}` must be 1-{MAX_TASK_ID_CHARS} lowercase kebab-case characters",
            task.id
        )));
    }
    validate_text(&task.title, "title", MAX_TITLE_CHARS, true)?;
    for (name, value) in [
        ("description", &task.description),
        ("context", &task.context),
        ("purpose", &task.purpose),
        ("expected_outcome", &task.expected_outcome),
    ] {
        validate_text(value, name, MAX_DETAIL_CHARS, false)?;
    }
    if validate_set_order {
        validate_sorted_unique(&task.depends_on, "depends_on")?;
        validate_sorted_unique(&task.requirements, "requirements")?;
        validate_sorted_unique(&task.regression_tests, "regression_tests")?;
        validate_sorted_unique(&task.required_read_paths, "required_read_paths")?;
    }
    if task.required_read_paths.len() > 8
        || !task.required_read_paths.is_empty() && task.kind.is_review()
        || task.required_read_paths.iter().any(|path| {
            path.len() > 256
                || path.contains(['\\', ':'])
                || path.chars().any(char::is_control)
                || path
                    .split('/')
                    .any(|part| part.trim() != part || matches!(part, "" | "." | ".."))
        })
    {
        return Err(TaskQueueError::invalid(format!(
            "task `{}` may declare at most eight canonical component-relative required_read_paths on authoring phases only",
            task.id
        )));
    }
    if task.regression_tests.len() > 16
        || !task.regression_tests.is_empty()
            && !matches!(
                task.kind,
                TaskKind::Test | TaskKind::Implementation | TaskKind::ContractTest
            )
        || task
            .regression_tests
            .iter()
            .any(|name| !valid_regression_name(name))
    {
        return Err(TaskQueueError::invalid(format!(
            "task `{}` may name at most 16 exact Rust regression test cases on authoring phases only",
            task.id
        )));
    }
    if task.kind == TaskKind::ContractTest
        && (task.regression_tests.is_empty() || task.requirements.is_empty())
    {
        return Err(TaskQueueError::invalid(format!(
            "public-contract task `{}` must name exact passing tests and link to a requirement",
            task.id
        )));
    }
    for requirement in &task.requirements {
        let Some((source, locator)) = requirement.split_once('#') else {
            return Err(TaskQueueError::invalid(format!(
                "task `{}` requirement `{requirement}` must contain a source and `#` locator",
                task.id
            )));
        };
        if requirement.matches('#').count() != 1 {
            return Err(TaskQueueError::invalid(format!(
                "task `{}` requirement `{requirement}` must contain exactly one `#` locator separator",
                task.id
            )));
        }
        if source.trim().is_empty() || locator.trim().is_empty() {
            return Err(TaskQueueError::invalid(format!(
                "task `{}` requirement `{requirement}` must have nonblank source and locator",
                task.id
            )));
        }
        if !valid_requirement_locator(locator) {
            return Err(TaskQueueError::invalid(format!(
                "task `{}` requirement `{requirement}` locator must be canonical kebab-case: alphanumeric words joined by single hyphens, matching the referenced clause's heading slug exactly; punctuation and glued aliases are rejected so resolution stays unique",
                task.id
            )));
        }
    }

    task.timestamps
        .created_at
        .validate(&format!("task `{}` timestamps.created_at", task.id))?;
    task.timestamps
        .updated_at
        .validate(&format!("task `{}` timestamps.updated_at", task.id))?;
    if task.timestamps.updated_at < task.timestamps.created_at {
        return Err(TaskQueueError::invalid(format!(
            "task `{}` updated_at must not precede created_at",
            task.id
        )));
    }
    match (task.status, &task.timestamps.completed_at) {
        (TaskStatus::Completed, Some(completed_at)) => {
            completed_at.validate(&format!("task `{}` timestamps.completed_at", task.id))?;
            if completed_at < &task.timestamps.updated_at {
                return Err(TaskQueueError::invalid(format!(
                    "task `{}` completed_at must not precede updated_at",
                    task.id
                )));
            }
        }
        (TaskStatus::Completed, None) if task.timestamps.recovered => {}
        (TaskStatus::Completed, None) => {
            return Err(TaskQueueError::invalid(format!(
                "completed task `{}` requires timestamps.completed_at",
                task.id
            )));
        }
        (_, Some(_)) => {
            return Err(TaskQueueError::invalid(format!(
                "non-completed task `{}` requires timestamps.completed_at: null",
                task.id
            )));
        }
        (_, None) => {}
    }
    match (task.status, task.blocked_reason.as_deref()) {
        (TaskStatus::Blocked | TaskStatus::AwaitingDecision, Some(reason))
            if !reason.trim().is_empty() => {}
        (TaskStatus::Blocked | TaskStatus::AwaitingDecision, _) => {
            return Err(TaskQueueError::invalid(format!(
                "{} task `{}` requires a nonblank blocked_reason",
                task_status_name(task.status),
                task.id
            )));
        }
        (_, None) => {}
        (_, Some(_)) => {
            return Err(TaskQueueError::invalid(format!(
                "{} task `{}` requires blocked_reason: null",
                task_status_name(task.status),
                task.id
            )));
        }
    }
    match (task.status, &task.recovery_state) {
        (TaskStatus::InProgress, Some(recovery)) => {
            if recovery.state != RecoveryStateKind::Fenced {
                return Err(TaskQueueError::invalid(format!(
                    "in-progress task `{}` has an unsupported recovery state",
                    task.id
                )));
            }
            if !valid_attempt_id(&recovery.attempt_id) {
                return Err(TaskQueueError::invalid(format!(
                    "in-progress task `{}` recovery attempt ID `{}` must use the bounded `attempt-NNNN` form",
                    task.id, recovery.attempt_id
                )));
            }
            validate_text(
                &recovery.reason,
                "recovery_state.reason",
                MAX_DETAIL_CHARS,
                false,
            )?;
        }
        (TaskStatus::InProgress, None) => {}
        (_, Some(_)) => {
            return Err(TaskQueueError::invalid(format!(
                "{} task `{}` requires recovery_state: null",
                task_status_name(task.status),
                task.id
            )));
        }
        (_, None) => {}
    }
    Ok(())
}

fn validate_acyclic(
    tasks: &[Task],
    positions: &BTreeMap<&str, usize>,
) -> std::result::Result<(), TaskQueueError> {
    let mut states = vec![VisitState::Unvisited; tasks.len()];
    for index in 0..tasks.len() {
        visit_task(index, tasks, positions, &mut states)?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum VisitState {
    Unvisited,
    Visiting,
    Visited,
}

fn visit_task(
    index: usize,
    tasks: &[Task],
    positions: &BTreeMap<&str, usize>,
    states: &mut [VisitState],
) -> std::result::Result<(), TaskQueueError> {
    match states[index] {
        VisitState::Visited => return Ok(()),
        VisitState::Visiting => {
            return Err(TaskQueueError::invalid(format!(
                "dependency cycle includes task `{}`",
                tasks[index].id
            )));
        }
        VisitState::Unvisited => {}
    }
    states[index] = VisitState::Visiting;
    for dependency in &tasks[index].depends_on {
        visit_task(positions[dependency.as_str()], tasks, positions, states)?;
    }
    states[index] = VisitState::Visited;
    Ok(())
}

fn validate_lifecycle_dependencies(
    task: &Task,
    tasks: &[Task],
    positions: &BTreeMap<&str, usize>,
) -> std::result::Result<(), TaskQueueError> {
    let required_predecessor = match task.kind {
        TaskKind::Test | TaskKind::Implementation => return Ok(()),
        TaskKind::ContractTest => TaskKind::Implementation,
        TaskKind::SourceReview => TaskKind::ContractTest,
        TaskKind::SecurityAudit if task.item.is_some() => TaskKind::SourceReview,
        TaskKind::SecurityAudit => TaskKind::Implementation,
        TaskKind::ComplianceReview => TaskKind::SecurityAudit,
    };
    if has_transitive_dependency_of_kind(task, required_predecessor, tasks, positions) {
        Ok(())
    } else {
        Err(TaskQueueError::invalid(format!(
            "{} task `{}` must depend on a preceding {} task",
            task_kind_name(task.kind),
            task.id,
            task_kind_name(required_predecessor)
        )))
    }
}

fn has_transitive_dependency_of_kind(
    task: &Task,
    expected: TaskKind,
    tasks: &[Task],
    positions: &BTreeMap<&str, usize>,
) -> bool {
    let mut pending = task
        .depends_on
        .iter()
        .map(|dependency| positions[dependency.as_str()])
        .collect::<Vec<_>>();
    let mut visited = BTreeSet::new();
    while let Some(index) = pending.pop() {
        if !visited.insert(index) {
            continue;
        }
        let dependency = &tasks[index];
        if dependency.kind == expected {
            return true;
        }
        pending.extend(
            dependency
                .depends_on
                .iter()
                .map(|next| positions[next.as_str()]),
        );
    }
    false
}

fn validate_revision(value: &str, field: &str) -> std::result::Result<(), TaskQueueError> {
    let Some(hex) = value.strip_prefix(SHA256_PREFIX) else {
        return Err(TaskQueueError::invalid(format!(
            "`{field}` must start with `{SHA256_PREFIX}`"
        )));
    };
    if hex.len() != SHA256_HEX_LENGTH
        || !hex
            .bytes()
            .all(|character| character.is_ascii_digit() || (b'a'..=b'f').contains(&character))
    {
        return Err(TaskQueueError::invalid(format!(
            "`{field}` must contain {SHA256_HEX_LENGTH} lowercase hexadecimal digits"
        )));
    }
    Ok(())
}

fn valid_regression_name(name: &str) -> bool {
    name.len() <= 256
        && name.split("::").all(|part| {
            let mut bytes = part.bytes();
            bytes
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && bytes.all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// A requirement locator is canonical kebab-case: every hyphen-joined segment
/// is nonempty and pure ASCII alphanumeric. This is exactly the shape the
/// heading/label slug of a referenced clause produces, so a valid locator
/// resolves to its clause slug without punctuation-stripping or alias
/// collapsing; glued aliases and empty segments would change the slug and are
/// rejected to preserve uniqueness.
fn valid_requirement_locator(value: &str) -> bool {
    !value.is_empty()
        && !value.chars().any(char::is_control)
        && value.split('-').all(|segment| {
            !segment.is_empty() && segment.bytes().all(|byte| byte.is_ascii_alphanumeric())
        })
}

pub(crate) fn valid_task_id(value: &str) -> bool {
    !value.is_empty()
        && value.chars().count() <= MAX_TASK_ID_CHARS
        && !value.starts_with('-')
        && !value.ends_with('-')
        && value.bytes().all(|character| {
            character.is_ascii_lowercase() || character.is_ascii_digit() || character == b'-'
        })
        && !value.contains("--")
}

fn valid_attempt_id(value: &str) -> bool {
    let Some(number) = value.strip_prefix("attempt-") else {
        return false;
    };
    number.len() == 4 && number.bytes().all(|character| character.is_ascii_digit())
}

fn validate_text(
    value: &str,
    field: &str,
    maximum_chars: usize,
    single_line: bool,
) -> std::result::Result<(), TaskQueueError> {
    if value.trim().is_empty()
        || value != value.trim()
        || value.chars().count() > maximum_chars
        || (single_line && value.contains(['\n', '\r']))
    {
        return Err(TaskQueueError::invalid(format!(
            "`{field}` must be nonblank, trimmed{} and at most {maximum_chars} characters",
            if single_line { ", one line" } else { "" }
        )));
    }
    Ok(())
}

fn validate_sorted_unique(
    values: &[String],
    field: &str,
) -> std::result::Result<(), TaskQueueError> {
    if values.iter().any(|value| value.trim().is_empty()) {
        return Err(TaskQueueError::invalid(format!(
            "`{field}` entries must be nonblank"
        )));
    }
    if values.windows(2).any(|pair| pair[0] >= pair[1]) {
        return Err(TaskQueueError::invalid(format!(
            "`{field}` must be lexically sorted and duplicate-free"
        )));
    }
    Ok(())
}

fn task_kind_name(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::Test => "test",
        TaskKind::Implementation => "implementation",
        TaskKind::ContractTest => "contract-test",
        TaskKind::SourceReview => "source-review",
        TaskKind::SecurityAudit => "security-audit",
        TaskKind::ComplianceReview => "compliance-review",
    }
}

fn task_status_name(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Pending => "pending",
        TaskStatus::InProgress => "in-progress",
        TaskStatus::Blocked => "blocked",
        TaskStatus::AwaitingDecision => "awaiting-decision",
        TaskStatus::Completed => "completed",
    }
}

fn revalidation_state_name(state: RevalidationState) -> &'static str {
    match state {
        RevalidationState::Current => "current",
        RevalidationState::Stale => "stale",
    }
}

fn staleness_cause_kind_name(kind: StalenessCauseKind) -> &'static str {
    match kind {
        StalenessCauseKind::ComponentRequirementsRevisionChanged => {
            "component-requirements-revision-changed"
        }
        StalenessCauseKind::ComponentContractRevisionChanged => {
            "component-contract-revision-changed"
        }
        StalenessCauseKind::ComponentDesignRevisionChanged => "component-design-revision-changed",
        StalenessCauseKind::ParentContractRevisionChanged => "parent-contract-revision-changed",
    }
}

fn decimal(bytes: &[u8], start: usize, end: usize) -> u32 {
    bytes[start..end]
        .iter()
        .fold(0, |value, digit| value * 10 + u32::from(digit - b'0'))
}

fn days_in_month(year: u32, month: u32) -> u32 {
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if year.is_multiple_of(400) || (year.is_multiple_of(4) && !year.is_multiple_of(100)) => {
            29
        }
        2 => 28,
        _ => 0,
    }
}

#[derive(Deserialize)]
struct VersionProbe {
    schema_version: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(id: &str, status: TaskStatus, deps: &[&str]) -> Task {
        Task {
            item: None,
            id: id.to_owned(),
            title: id.to_owned(),
            description: String::new(),
            context: String::new(),
            purpose: String::new(),
            expected_outcome: String::new(),
            regression_tests: Vec::new(),
            required_read_paths: Vec::new(),
            kind: TaskKind::Implementation,
            status,
            depends_on: deps.iter().map(|dep| (*dep).to_owned()).collect(),
            requirements: Vec::new(),
            timestamps: TaskTimestamps {
                created_at: Timestamp::default(),
                updated_at: Timestamp::default(),
                completed_at: None,
                recovered: false,
            },
            blocked_reason: None,
            recovery_state: None,
            acceptance_id: None,
            disposition: None,
        }
    }

    #[test]
    fn next_ready_task_is_first_pending_with_all_deps_completed() {
        assert_eq!(next_ready_task_id(&[]), None);
        assert_eq!(
            next_ready_task_id(&[task("a", TaskStatus::Pending, &[])]),
            Some("a".to_owned())
        );
        // A pending task whose dependency is not complete is not ready.
        let tasks = vec![
            task("a", TaskStatus::Pending, &["b"]),
            task("b", TaskStatus::Pending, &[]),
        ];
        assert_eq!(next_ready_task_id(&tasks), Some("b".to_owned()));
        // Once the dependency completes, the dependent becomes the next task.
        let tasks = vec![
            task("a", TaskStatus::Pending, &["b"]),
            task("b", TaskStatus::Completed, &[]),
        ];
        assert_eq!(next_ready_task_id(&tasks), Some("a".to_owned()));
        // In-progress and blocked tasks are never ready.
        let tasks = vec![
            task("a", TaskStatus::InProgress, &[]),
            task("b", TaskStatus::Blocked, &[]),
        ];
        assert_eq!(next_ready_task_id(&tasks), None);
        // A dependency missing from the queue is never satisfied.
        let tasks = vec![task("a", TaskStatus::Pending, &["missing"])];
        assert_eq!(next_ready_task_id(&tasks), None);
    }

    #[test]
    fn ready_task_ids_lists_every_ready_task_in_queue_order() {
        // The first ready task is exactly the next task.
        let tasks = vec![
            task("a", TaskStatus::Completed, &[]),
            task("b", TaskStatus::Pending, &[]),
            task("c", TaskStatus::Pending, &["a"]),
            task("d", TaskStatus::Pending, &["b"]),
        ];
        assert_eq!(ready_task_ids(&tasks), vec!["b".to_owned(), "c".to_owned()]);
        assert_eq!(
            ready_task_ids(&tasks).into_iter().next(),
            next_ready_task_id(&tasks)
        );
        // A pending task whose dependency is not complete is excluded, and the
        // list stays in declared queue order.
        let tasks = vec![
            task("a", TaskStatus::Pending, &["b"]),
            task("b", TaskStatus::Pending, &[]),
            task("c", TaskStatus::Completed, &[]),
        ];
        assert_eq!(ready_task_ids(&tasks), vec!["b".to_owned()]);
        // No ready tasks yields an empty list.
        let tasks = vec![task("a", TaskStatus::InProgress, &[])];
        assert!(ready_task_ids(&tasks).is_empty());
    }

    #[test]
    fn all_states_lists_the_closed_set_in_declaration_order() {
        let names: Vec<&str> = TaskStatus::all_states()
            .iter()
            .copied()
            .map(|state| match state {
                TaskStatus::Pending => "pending",
                TaskStatus::InProgress => "in-progress",
                TaskStatus::Blocked => "blocked",
                TaskStatus::AwaitingDecision => "awaiting-decision",
                TaskStatus::Completed => "completed",
            })
            .collect();
        assert_eq!(
            names,
            vec![
                "pending",
                "in-progress",
                "blocked",
                "awaiting-decision",
                "completed"
            ]
        );
    }

    #[test]
    fn dependencies_completed_covers_direct_and_transitive_chains() {
        // No dependencies is trivially completed.
        assert!(dependencies_completed(
            &task("a", TaskStatus::Blocked, &[]),
            &[]
        ));
        // A completed direct dependency suffices.
        let tasks = vec![
            task("a", TaskStatus::Blocked, &["b"]),
            task("b", TaskStatus::Completed, &[]),
        ];
        assert!(dependencies_completed(&tasks[0], &tasks));
        // A pending direct dependency fails.
        let tasks = vec![
            task("a", TaskStatus::Blocked, &["b"]),
            task("b", TaskStatus::Pending, &[]),
        ];
        assert!(!dependencies_completed(&tasks[0], &tasks));
        // A missing dependency fails.
        let tasks = vec![task("a", TaskStatus::Blocked, &["missing"])];
        assert!(!dependencies_completed(&tasks[0], &tasks));
        // Transitive completion follows the whole chain.
        let tasks = vec![
            task("a", TaskStatus::Blocked, &["b"]),
            task("b", TaskStatus::Completed, &["c"]),
            task("c", TaskStatus::Completed, &[]),
        ];
        assert!(dependencies_completed(&tasks[0], &tasks));
        let tasks = vec![
            task("a", TaskStatus::Blocked, &["b"]),
            task("b", TaskStatus::Completed, &["c"]),
            task("c", TaskStatus::Pending, &[]),
        ];
        assert!(!dependencies_completed(&tasks[0], &tasks));
    }

    fn task_with_status(id: &str, status: TaskStatus, reason: Option<&str>) -> Task {
        let mut task = task(id, status, &[]);
        let instant = Timestamp("2020-01-01T00:00:00Z".to_owned());
        task.timestamps.created_at = instant.clone();
        task.timestamps.updated_at = instant;
        task.blocked_reason = reason.map(|reason| reason.to_owned());
        // validate_text requires every detail field to be nonblank and trimmed;
        // the base task() helper leaves them empty, so populate them here.
        task.description = "detail".to_owned();
        task.context = "detail".to_owned();
        task.purpose = "detail".to_owned();
        task.expected_outcome = "detail".to_owned();
        task
    }

    #[test]
    fn awaiting_decision_allows_pause_and_resume_transitions() {
        // A running task may pause for a decision, and resume or reset after it.
        let mut status = TaskStatus::InProgress;
        assert!(status.can_transition_to(TaskStatus::AwaitingDecision));
        status = TaskStatus::AwaitingDecision;
        assert!(status.can_transition_to(TaskStatus::InProgress));
        assert!(status.can_transition_to(TaskStatus::Pending));
        // No decision state may jump straight to completion.
        assert!(!status.can_transition_to(TaskStatus::Completed));
        // The pause is only reachable from active work, not a clean pending.
        assert!(!TaskStatus::Pending.can_transition_to(TaskStatus::AwaitingDecision));
    }

    #[test]
    fn awaiting_decision_task_is_never_ready() {
        // A paused task is not the next ready task; the pending sibling is.
        let tasks = vec![
            task_with_status("a", TaskStatus::AwaitingDecision, Some("reason")),
            task("b", TaskStatus::Pending, &[]),
        ];
        assert_eq!(next_ready_task_id(&tasks), Some("b".to_owned()));
    }

    #[test]
    fn requirement_locators_keep_hyphens_canonical_and_resolve_exactly() {
        // Queue admission enforces the canonical kebab-case locator shape:
        // alphanumeric words joined by single hyphens.
        let mut task = task_with_status("a", TaskStatus::Pending, None);
        task.requirements = vec!["CONTRACT.md#2-library-embedding-api-blad-library-v1".to_owned()];
        assert!(validate_task(&task, true).is_ok());
        task.requirements = vec!["CONTRACT.md#-a".to_owned()];
        assert!(
            validate_task(&task, true).is_err(),
            "empty segment rejected"
        );
        task.requirements = vec!["CONTRACT.md#a-".to_owned()];
        assert!(
            validate_task(&task, true).is_err(),
            "empty segment rejected"
        );
        task.requirements = vec!["CONTRACT.md#a\u{1}".to_owned()];
        assert!(
            validate_task(&task, true).is_err(),
            "control character rejected"
        );
        task.requirements = vec!["CONTRACT.md#Behavioral-guarantees#extra".to_owned()];
        assert!(
            validate_task(&task, true).is_err(),
            "a second `#` separator rejected"
        );

        // Resolution keeps hyphens: the heading slug preserves every hyphen
        // as a segment separator, never stripping or collapsing them, so the
        // canonical locator resolves to its clause exactly and uniquely.
        let text = "# Contract\n\n### 2. Library Embedding API (`blad.library/v1`)\n\nHost-owned sub-viewport rendering.\n";
        let index = crate::task_commands::task_brief::LocatorIndex::new([("CONTRACT.md", text)]);
        assert_eq!(
            index.resolve("CONTRACT.md#2-library-embedding-api-blad-library-v1"),
            Some(3)
        );
        // A punctuation-glued alias is not the heading slug: it does not
        // resolve, so uniqueness is not loosened by alias matching.
        assert_eq!(
            index.resolve("CONTRACT.md#2-library-embedding-api-bladlibraryv1"),
            None
        );
        // Ordinary kebab-case labels and headings remain valid and resolve.
        task.requirements = vec!["REQUIREMENTS.md#REQ-TEST".to_owned()];
        assert!(validate_task(&task, true).is_ok());
    }

    #[test]
    fn awaiting_decision_requires_a_nonblank_reason() {
        // Without a reason the pause is not actionable and is invalid.
        assert!(
            validate_task(
                &task_with_status("a", TaskStatus::AwaitingDecision, None),
                true
            )
            .is_err()
        );
        // With a reason it is a valid controlled pause.
        assert!(
            validate_task(
                &task_with_status(
                    "a",
                    TaskStatus::AwaitingDecision,
                    Some("awaiting decision on X")
                ),
                true
            )
            .is_ok()
        );
    }

    #[test]
    fn awaiting_decision_rejects_stale_completion_and_recovery_fields() {
        // A non-completed task may not carry a completed_at.
        let mut task = task_with_status("a", TaskStatus::AwaitingDecision, Some("reason"));
        task.timestamps.completed_at = Some(Timestamp("2020-01-01T00:00:00Z".to_owned()));
        assert!(validate_task(&task, true).is_err());
        task.timestamps.completed_at = None;
        assert!(validate_task(&task, true).is_ok());
    }

    #[test]
    fn unknown_completion_requires_provenance_without_weakening_known_date_validation() {
        let mut task = task_with_status("historic", TaskStatus::Completed, None);
        assert!(validate_task(&task, true).is_err());
        task.timestamps.recovered = true;
        assert!(validate_task(&task, true).is_ok());
        task.timestamps.completed_at = Some(Timestamp("2019-01-01T00:00:00Z".to_owned()));
        assert!(validate_task(&task, true).is_err());
        task.timestamps.completed_at = Some(Timestamp("2020-02-31T00:00:00Z".to_owned()));
        assert!(validate_task(&task, true).is_err());
        task.timestamps.completed_at = Some(task.timestamps.updated_at.clone());
        assert!(validate_task(&task, true).is_ok());
        task.status = TaskStatus::Pending;
        assert!(validate_task(&task, true).is_err());
    }

    const REPAIRABLE_QUEUE: &str = r#"
schema_version: 1
component:
  requirements_revision: sha256:0000000000000000000000000000000000000000000000000000000000000000
  contract_revision: sha256:0000000000000000000000000000000000000000000000000000000000000000
  design_revision: sha256:0000000000000000000000000000000000000000000000000000000000000000
  parent_contract: null
  revalidation:
    state: current
    checked_at: 2026-08-16T12:19:23Z
    stale_since: null
    causes: []
tasks:
  - id: a
    title: A
    description: A
    context: A
    purpose: A
    expected_outcome: A
    kind: test
    status: pending
    depends_on: []
    requirements: []
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: null
    recovery_state: null
  - id: b
    title: B
    description: B
    context: B
    purpose: B
    expected_outcome: B
    kind: implementation
    status: pending
    depends_on: [a]
    requirements:
      - REQUIREMENTS.md#B
      - REQUIREMENTS.md#A
      - REQUIREMENTS.md#A
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: null
    recovery_state: null
"#;

    #[test]
    fn repairable_parse_skips_only_set_list_ordering() {
        // The strict parser rejects the unsorted, duplicated requirements.
        assert!(parse(REPAIRABLE_QUEUE).is_err());
        // The repairable parser accepts them and enforces everything else.
        let mut queue = parse_repairable(REPAIRABLE_QUEUE).expect("repairable parse");
        normalize_set_lists(&mut queue);
        validate(&queue).expect("normalized queue validates");
        let task = &queue.tasks[1];
        assert_eq!(task.depends_on, vec!["a".to_owned()]);
        assert_eq!(
            task.requirements,
            vec![
                "REQUIREMENTS.md#A".to_owned(),
                "REQUIREMENTS.md#B".to_owned()
            ]
        );
        // The normalized queue serializes canonically and re-parses strictly.
        let canonical = serialize(&queue).expect("serialize");
        parse(&canonical).expect("canonical round-trip");
    }

    #[test]
    fn repairable_parse_still_rejects_every_other_defect() {
        let broken = REPAIRABLE_QUEUE.replace("title: B", "title: [B]");
        assert!(
            parse_repairable(&broken).is_err(),
            "a non-scalar title must fail"
        );
        let unsupported = REPAIRABLE_QUEUE.replace("schema_version: 1", "schema_version: 99");
        assert!(matches!(
            parse_repairable(&unsupported),
            Err(TaskQueueError::UnsupportedVersion { .. })
        ));
        let unknown_dependency =
            REPAIRABLE_QUEUE.replace("depends_on: [a]", "depends_on: [missing]");
        assert!(
            parse_repairable(&unknown_dependency).is_err(),
            "unknown dependencies must fail"
        );
    }
    #[test]
    fn a_delivery_item_exposes_only_its_current_phase_under_the_public_id() {
        let mut implementation = task("acp-implement-code", TaskStatus::Completed, &[]);
        let mut contract = task(
            "acp-contract-tests",
            TaskStatus::Blocked,
            &["acp-implement-code"],
        );
        let mut review = task("acp-source-review", TaskStatus::Pending, &[]);
        for phase in [&mut implementation, &mut contract, &mut review] {
            phase.item = Some("acp".into());
        }
        let mut tasks = vec![implementation, contract, review];
        assert_eq!(current_phases(&tasks), vec![&tasks[1]]);
        assert!(current_phase(&tasks, "acp-contract-tests").is_none());
        assert!(ready_task_ids(&tasks).is_empty());
        tasks[1].status = TaskStatus::Completed;
        assert_eq!(ready_task_ids(&tasks), ["acp"]);
    }
}
