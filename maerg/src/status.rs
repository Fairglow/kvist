//! Deterministic, read-only project status rendering.

use std::path::{Path, PathBuf};

use clap::ValueEnum;

use crate::{
    project_state::{
        ComponentInspection, ComponentState, ProjectInspection, ProjectState, RevalidationCause,
    },
    task_commands::{self, CheckpointBlocker, RunInspection, TaskContext},
    task_queue::{StalenessCauseKind, Task, TaskQueue, TaskStatus},
};

/// Presentation format for the versioned status report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum StatusFormat {
    /// Stable human-readable text intended for terminals and simple scripts.
    Text,
    /// Stable compact JSON intended for structured automation.
    Json,
    /// High-level human-friendly project overview with progress and next tasks.
    Overview,
}

/// Inspects one task in one component, read-only and guard-free:
/// no capture, no locks, no inference. This is the inspection
/// surface for blocked and other non-decision tasks, so a fenced or
/// in-progress task elsewhere in the component cannot hide the
/// diagnostic for this one. The report leads with the first
/// diagnostic (the failing test or compile error, not the whole
/// nested verification transcript) and names the recovery command
/// for the task's class: retry, reopen, decide, or disposition.
/// Structured JSON: prose fields (`first_diagnostic`, `reason`,
/// `brief`, `rationale`) are the Markdown Bark and Krona render;
/// `next` and `retry` are the commands to run.
pub fn render_task_value(
    project_dir: &Path,
    component: &Path,
    task_id: &str,
) -> crate::Result<serde_json::Value> {
    let component_dir = project_dir.join(component);
    let queue = task_commands::read_queue(&component_dir)?;
    let task = crate::task_queue::current_phase(&queue.tasks, task_id).ok_or_else(|| {
        crate::KvistError::TaskNotFound {
            component: component.to_path_buf(),
            task_id: task_id.to_owned(),
        }
    })?;
    let label = crate::task_queue::visible_status(task, crate::bark::status_label(task.status));
    let component_arg = crate::task_commands::decisions::component_argument(component);
    let task_arg = crate::task_commands::decisions::shell_token(task.public_id());
    let (first_diagnostic, reason) = match &task.blocked_reason {
        Some(reason) => (
            first_diagnostic(reason),
            Some(reason.lines().next().unwrap_or("").trim().to_owned()),
        ),
        None => (None, None),
    };
    let next = match task.status {
        TaskStatus::Blocked => vec![
            format!(
                "Reopen without inference: `kvist task transition {component_arg} {task_arg} pending`, then `kvist task run {component_arg} {task_arg}`."
            ),
            "A blocked task is a failure, not a decision: `kvist decision` is reserved for tasks awaiting a human decision.".to_owned(),
        ],
        TaskStatus::AwaitingDecision => vec![
            format!("This task needs a human decision: `kvist decision {component_arg} show {task_arg}`."),
            format!("Get alternatives with `kvist decision {component_arg} options --task {task_arg}`."),
        ],
        TaskStatus::InProgress => vec![format!(
            "This task is in progress or fenced. Disposition its attempt first: `kvist recover {component_arg} task {task_arg}` (preview) or `kvist task log {component_arg} {task_arg}`."
        )],
        TaskStatus::Pending => vec![format!(
            "Ready when its dependencies complete: `kvist task run {component_arg} {task_arg}`."
        )],
        TaskStatus::Completed => vec!["Completed. No action needed.".to_owned()],
    };
    let retry = (task.recovery_state.is_none() && matches!(task.status, TaskStatus::Blocked))
        .then(|| task_commands::task_retry_command(component, task.public_id()));
    Ok(serde_json::json!({
        "component": component.to_string_lossy(),
        "task": task.public_id(),
        "title": task.title,
        "phase": task.phase_label(),
        "state": label,
        "first_diagnostic": first_diagnostic,
        "reason": reason,
        "brief": task.description,
        "purpose": task.purpose,
        "expected_outcome": task.expected_outcome,
        "requirements": task.requirements,
        "regression_tests": task.regression_tests,
        "next": next,
        "retry": retry,
        "rationale": first_diagnostic.as_deref().unwrap_or_else(|| {
            reason.as_deref().unwrap_or("No reason recorded.")
        }),
    }))
}

/// Markdown rendering of one task's inspection, for presenters
/// that still want a single prose block.
pub fn render_task(project_dir: &Path, component: &Path, task_id: &str) -> crate::Result<String> {
    let value = render_task_value(project_dir, component, task_id)?;
    let mut out = format!(
        "# {}\n\n**Task:** `{}`  \n**Phase:** {}  \n**State:** `{}`\n\n",
        value["title"].as_str().unwrap_or(""),
        value["task"].as_str().unwrap_or(""),
        value["phase"].as_str().unwrap_or(""),
        value["state"].as_str().unwrap_or(""),
    );
    if let Some(first) = value["first_diagnostic"].as_str() {
        out.push_str(&format!("## First diagnostic\n\n{first}\n\n"));
    }
    if let Some(reason) = value["reason"].as_str() {
        out.push_str(&format!("## Why execution paused\n\n{reason}\n\n"));
    }
    out.push_str(&format!(
        "## Brief\n\n{}",
        value["brief"].as_str().unwrap_or("")
    ));
    if let Some(purpose) = value["purpose"].as_str().filter(|text| !text.is_empty()) {
        out.push_str(&format!("\n\n**Purpose:** {purpose}"));
    }
    if let Some(outcome) = value["expected_outcome"]
        .as_str()
        .filter(|text| !text.is_empty())
    {
        out.push_str(&format!("\n\n**Expected outcome:** {outcome}"));
    }
    out.push_str("\n\n## Next steps\n\n");
    if let Some(next) = value["next"].as_array() {
        for step in next {
            out.push_str(&format!("- {}\n", step.as_str().unwrap_or("")));
        }
    }
    if let Some(retry) = value["retry"].as_str() {
        out.push_str(&format!("\n**Retry without accepting:** `{retry}`.\n"));
    }
    Ok(out)
}

/// The first diagnostic worth a human's attention: the first
/// `Failing libtest cases` entry, the first compiler/clippy
/// `error…` line, or the first `Failing test:` line, with the
/// leading narrative sentence dropped. Falls back to `None` when
/// the reason carries no recognizable diagnostic, so the caller
/// shows the reason's first line instead.
fn first_diagnostic(reason: &str) -> Option<String> {
    for line in reason.lines() {
        let line = line.trim();
        if let Some(rest) = line.strip_prefix("- ")
            && (rest.starts_with("Failing") || rest.contains(" panicked at "))
        {
            return Some(rest.to_owned());
        }
        if line.starts_with("error") && line.contains(" --> ") {
            return Some(line.to_owned());
        }
        if let Some(rest) = line.strip_prefix("Failing test:") {
            return Some(rest.trim().to_owned());
        }
    }
    None
}

/// Renders project inspection and read-only workflow diagnostics.
/// Every status variant is read-only and guard-free: it reads
/// artifacts and queues only, never acquires a lock, never checks
/// a capture, and never refuses because some other task is
/// in-progress or fenced. Call it at any time; a fenced task is
/// reported as a fence, not as a reason to hide the status.
pub fn render(
    inspection: &ProjectInspection,
    format: StatusFormat,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    match format {
        StatusFormat::Text => render_text(inspection, only_documents, only_impls, unfinished),
        StatusFormat::Json => render_json(inspection, only_documents, only_impls, unfinished),
        StatusFormat::Overview => render_overview(inspection),
    }
}

/// Renders the status report as structured JSON: a compact
/// `summary` by default (project state, per-component counts, the
/// next ready task, and one line per attention item), with the
/// full artifact/hold detail only when `verbose` is set. This is
/// the default representation; `--verbose` is the only way to
/// ask for more, so a bare `kvist status` stays short.
pub fn render_json_value(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
    verbose: bool,
) -> serde_json::Value {
    let mut value = serde_json::json!({
        "format_version": 1,
        "project_path": inspection.project_dir.to_string_lossy(),
        "project_state": inspection.state.name(),
        "component_root": inspection.component_root.as_ref().map(|root| root.to_string_lossy().into_owned()),
        "root_diagnostic": inspection.root_diagnostic.clone(),
        "guidance": inspection.guidance.clone(),
        "discovery_error": inspection.discovery_error.clone(),
    });
    if verbose {
        // The exhaustive report: artifacts, revalidation causes,
        // holds, and checkpoints, as the legacy JSON render built it.
        if let Ok(report) = serde_json::from_str::<serde_json::Value>(&render_json(
            inspection,
            only_documents,
            only_impls,
            unfinished,
        )) {
            value["detail"] = report;
        }
    }
    let mut components = Vec::new();
    let mut attention = Vec::new();
    let execution_policy = std::cell::OnceCell::new();
    for component in &inspection.components {
        let queue = read_component_queue(inspection, component);
        let execution = execution_blocker(
            inspection,
            component,
            queue.as_ref().ok(),
            &execution_policy,
        );
        let run = run_inspection(inspection, component, queue.as_ref().ok());
        if unfinished
            && execution.is_none()
            && run.checkpoint.is_none()
            && is_finished(component, queue.as_ref().ok())
        {
            continue;
        }
        let facts = queue
            .as_ref()
            .ok()
            .map(|queue| queue_task_facts(queue, &run));
        let (total, completed, ready_count, in_progress) =
            facts.as_ref().map_or((0, 0, 0, 0), |facts| {
                (
                    facts.total,
                    facts.completed,
                    facts.ready_count,
                    facts.in_progress,
                )
            });
        let next = facts
            .as_ref()
            .and_then(|facts| facts.next.map(|task| task.public_id()));
        let blocked: Vec<&Task> = facts
            .as_ref()
            .map_or(Vec::new(), |facts| facts.blocked.clone());
        let awaiting: Vec<&Task> = facts
            .as_ref()
            .map_or(Vec::new(), |facts| facts.awaiting.clone());
        components.push(serde_json::json!({
            "path": component.path.to_string_lossy(),
            "state": component.state.name(),
            "total": total,
            "completed": completed,
            "ready_count": ready_count,
            "in_progress": in_progress,
            "stuck_count": blocked.len(),
            "ask_count": awaiting.len(),
            "next": next,
            "execution_blocker": execution.as_ref().map(ExecutionBlocker::detail),
            // The checkpoint hold is part of the short summary, not
            // verbose-only detail: a dirty publishing checkout must
            // be visible from a bare `kvist status`.
            "checkpoint": run.checkpoint.as_ref().map(|blocker| serde_json::json!({
                "blocker": blocker,
                "guidance": checkpoint_guidance(blocker, &component.path),
            })),
        }));
        for task in blocked.iter().chain(&awaiting) {
            attention.push(serde_json::json!({
                "component": component.path.to_string_lossy(),
                "task": task.public_id(),
                "state": crate::task_queue::visible_status(task, crate::bark::status_label(task.status)),
                "reason": task.blocked_reason.as_deref().unwrap_or("no reason recorded"),
                "next": if task.status == TaskStatus::AwaitingDecision {
                    format!(
                        "kvist decision {} show {}",
                        crate::task_commands::decisions::component_argument(&component.path),
                        crate::task_commands::decisions::shell_token(task.public_id())
                    )
                } else {
                    format!(
                        "kvist status {} {}",
                        crate::task_commands::decisions::component_argument(&component.path),
                        crate::task_commands::decisions::shell_token(task.public_id())
                    )
                },
            }));
        }
    }
    value["summary"] = serde_json::json!({
        "components": components,
        "attention": attention,
        "rationale": "One line per component and per attention item; use --verbose for artifact, hold, and checkpoint detail.",
    });
    value
}

fn render_text(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    let mut output = format!(
        "status-format-version: 1\nproject: {}\nproject-state: {}",
        escape_text(&inspection.project_dir.to_string_lossy()),
        inspection.state.name()
    );
    match &inspection.component_root {
        Some(component_root) => {
            output.push_str("\ncomponent-root: ");
            output.push_str(&escape_text(&component_root.to_string_lossy()));
        }
        None => output.push_str("\ncomponent-root: unavailable"),
    }
    if let Some(error) = &inspection.discovery_error {
        output.push_str("\ndiscovery-error: ");
        output.push_str(&escape_text(error));
    }
    if let Some(conversion) = &inspection.conversion
        && conversion.state != crate::conversion_state::ConversionState::NotConverted
    {
        output.push_str("\nconversion-state: ");
        output.push_str(&escape_text(conversion.state.name()));
        if let Some(diagnostic) = &conversion.diagnostic {
            output.push_str("\nconversion-diagnostic: ");
            output.push_str(&escape_text(diagnostic));
        }
    }
    for artifact in &inspection.artifacts {
        output.push_str("\nroot-artifact: ");
        output.push_str(&escape_text(&artifact.path));
        output.push_str(": ");
        output.push_str(&escape_text(&artifact.status));
    }
    if let Some(diagnostic) = &inspection.root_diagnostic {
        output.push_str("\nroot-diagnostic: ");
        output.push_str(&escape_text(diagnostic));
    }
    if let Some(toolchain) = &inspection.toolchain {
        output.push_str("\nrust-verification: ");
        output.push_str(match toolchain.available {
            Some(true) => "ready",
            Some(false) => "blocked",
            None => "offline admission required",
        });
        if let Some(diagnostic) = &toolchain.diagnostic {
            output.push_str("\nrust-verification-diagnostic: ");
            output.push_str(&escape_text(diagnostic));
        }
    }
    if inspection.state != ProjectState::Current {
        output.push_str("\nNext Step: ");
        output.push_str(&project_action_line(inspection));
    }
    let execution_policy = std::cell::OnceCell::new();
    for component in &inspection.components {
        let queue = read_component_queue(inspection, component);
        let execution = execution_blocker(
            inspection,
            component,
            queue.as_ref().ok(),
            &execution_policy,
        );
        let run = run_inspection(inspection, component, queue.as_ref().ok());
        if unfinished
            && execution.is_none()
            && run.checkpoint.is_none()
            && is_finished(component, queue.as_ref().ok())
        {
            continue;
        }
        output.push_str("\ncomponent: ");
        output.push_str(&escape_text(&component.path.to_string_lossy()));
        output.push_str(" state: ");
        output.push_str(component.state.name());
        for artifact in &component.artifacts {
            if only_documents
                && !matches!(
                    artifact.path,
                    "REQUIREMENTS.md" | "CONTRACT.md" | "DESIGN.md"
                )
            {
                continue;
            }
            if only_impls && artifact.path != "IMPL.md" {
                continue;
            }
            output.push_str("\n  ");
            output.push_str(artifact.path);
            output.push_str(": ");
            output.push_str(artifact.state.name());
        }
        if !only_impls {
            if component.revalidation_causes.is_empty() {
                output.push_str("\n  revalidation-causes: []");
            } else {
                for cause in &component.revalidation_causes {
                    output.push_str("\n  cause: ");
                    output.push_str(staleness_kind_name(cause.kind));
                    output.push(' ');
                    output.push_str(&escape_text(&cause.path));
                    output.push_str(" expected ");
                    output.push_str(&escape_text(&cause.expected_revision));
                    output.push_str(" observed ");
                    output.push_str(&escape_text(&cause.observed_revision));
                }
            }
        }
        if component.state == ComponentState::Stale {
            output.push_str(&format!(
                "\n  Next Step: Component intent documents have changed. Run 'kvist component accept {}' after review to record their revisions.",
                escape_text(&component.path.to_string_lossy())
            ));
        } else if component.state == ComponentState::Blocked {
            if !component.recovery_blockers.is_empty() {
                output.push_str(&format!(
                    "\n  Recovery placeholders in {} must be resolved before acceptance or execution.",
                    escape_text(&component.recovery_blockers.join(", "))
                ));
            }
            let (blocked, decisions) = queue
                .as_ref()
                .map(|queue| guidance_entries(queue, &component.path.to_string_lossy()))
                .unwrap_or_default();
            if !blocked.is_empty() {
                output.push_str(&format!(
                "\n  Next Step: {} blocked task(s) need resolution; 'kvist help task-states' explains states and transitions.",
                blocked.len()
                ));
            }
            if let Some(details) = render_text_entries(&blocked, &decisions) {
                output.push_str(&details);
            }
        } else if component.state == ComponentState::Invalid {
            output.push_str(
                "\n  Next Step: The component contains invalid or malformed artifacts. Run 'kvist repair' to canonicalize a parseable queue, 'kvist doctor' for artifact-level detail, then re-run 'kvist status'.",
            );
        } else if component.state == ComponentState::Missing {
            output.push_str(&format!(
                "\n  Next Step: The component is missing required adjacent Kvist artifacts. Run 'kvist component new {}' to create its intent-document templates.",
                escape_text(&component.path.to_string_lossy())
            ));
        } else if component.state == ComponentState::UnsupportedVersion {
            output.push_str(
                "\n  Next Step: An artifact uses an unsupported schema version; upgrade the kvist binary ('kvist help concepts' explains the artifact set).",
            );
        }
        if let Some(blocker) = execution {
            output.push_str("\n  Execution unavailable: ");
            output.push_str(&escape_text(blocker.detail()));
        }
        for (task, reason) in run.contract_holds {
            output.push_str(&format!(
                "\n  Contract test held: {}\n    {}",
                escape_text(&task),
                escape_text(&reason)
            ));
        }
        for (task, reason) in run.handoff_holds {
            output.push_str(&format!(
                "\n  Verification handoff held: {}\n    {}",
                escape_text(&task),
                escape_text(&reason)
            ));
        }
        if let Some(blocker) = run.checkpoint {
            output.push_str("\n  checkpoint: ");
            output.push_str(checkpoint_label(&blocker));
            match &blocker {
                CheckpointBlocker::UnassignedItem { task_id } => {
                    output.push_str("\n    task: ");
                    output.push_str(&escape_text(task_id));
                }
                CheckpointBlocker::DirtyBaseline { paths } => {
                    for path in paths {
                        output.push_str(&format!(
                            "\n    {}: {}",
                            escape_text(&path.path),
                            checkpoint_path_state(path.staged, path.worktree)
                        ));
                    }
                }
                CheckpointBlocker::DefinitionMismatch {
                    ledger,
                    active_item,
                } => {
                    output.push_str("\n    ledger: ");
                    output.push_str(&escape_text(ledger));
                    if let Some(item) = active_item {
                        output.push_str("\n    active-item: ");
                        output.push_str(&escape_text(item));
                    }
                }
                CheckpointBlocker::DirtyPublishingCheckout { reason }
                | CheckpointBlocker::Unavailable { reason }
                | CheckpointBlocker::RetainedRecovery { reason } => {
                    output.push_str("\n    ");
                    output.push_str(&escape_text(reason));
                }
                CheckpointBlocker::PendingCheckpoint { commit } => {
                    output.push_str("\n    prepared commit: ");
                    output.push_str(&escape_text(commit));
                }
                CheckpointBlocker::Deferred => {}
            }
            if blocker.blocks_run() {
                output.push_str("\n  Next Step: ");
            } else {
                output.push_str("\n    ");
            }
            output.push_str(&checkpoint_guidance(&blocker, &component.path));
        }
    }
    output
}

/// The concrete next action for a non-current project state, naming the
/// repair command when the only defect is a canonicalizable TODO queue.
pub(crate) fn project_action_line(inspection: &ProjectInspection) -> String {
    match inspection.state {
        ProjectState::Uninitialized => {
            "Run 'kvist init' to create the Phase 1 root artifacts.".to_owned()
        }

        ProjectState::Partial => "Run 'kvist repair --dry-run'; use '--reset PATH' for missing artifacts. '--clean-slate' is only available when no tasks would be lost. Review the displayed proposal before approving.".to_owned(),
        ProjectState::Invalid => {
            let repairable = inspection.artifacts.iter().any(|artifact| {
                artifact.path.ends_with("TODOS.yaml")
                    && artifact
                        .status
                        .contains("must be lexically sorted and duplicate-free")
            });
            if repairable {
                "Run 'kvist repair' to canonicalize the affected TODO queues (it sorts and deduplicates their set-like lists), then re-run 'kvist status'.".to_owned()
            } else {
                "Run 'kvist repair' to restore missing timestamp metadata and normalize recoverable queues with backups. Queues that cannot be repaired without losing tasks are left untouched. Destructive changes require approval of the exact proposal; use '--dry-run' to preview.".to_owned()
            }
        }
        ProjectState::UnsupportedVersion => {
            "Use a binary supporting the artifact version, or preview repair for non-queue artifacts. Unsupported task queues are not reset or migrated.".to_owned()
        }
        ProjectState::Current => String::new(),
        ProjectState::Blocked => "Resolve the reported `kvist-recovery-blocker` placeholders in global intent; then review and accept affected components. The documents are structurally valid but not ready for execution.".to_owned(),
    }
}

/// Renders the canonical Markdown status document without changing native formats.
pub fn render_markdown(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    crate::status_markdown::render(inspection, only_documents, only_impls, unfinished)
}

/// Renders one component's details with only actionable global context.
pub fn render_component_markdown(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    crate::status_markdown::render_component(inspection, only_documents, only_impls, unfinished)
}

/// Renders one compact Markdown row per component with bounded queue facts.
pub fn render_summary_markdown(inspection: &ProjectInspection, unfinished: bool) -> String {
    crate::status_markdown::render_summary(inspection, unfinished, false, false)
}

/// A blocked or awaiting-decision task rendered for status guidance.
struct GuidanceEntry {
    id: String,
    reason: String,
    next: String,
}

/// Resolves a component-root-relative component path against the project.
fn component_directory(inspection: &ProjectInspection, component_path: &Path) -> PathBuf {
    match &inspection.component_root {
        Some(root) => {
            if root == Path::new(".") {
                inspection.project_dir.join(component_path)
            } else {
                inspection.project_dir.join(root).join(component_path)
            }
        }
        None => inspection.project_dir.join(component_path),
    }
}

pub(super) fn read_component_queue(
    inspection: &ProjectInspection,
    component: &ComponentInspection,
) -> crate::Result<TaskQueue> {
    task_commands::read_queue(&component_directory(inspection, &component.path))
}

pub(super) fn is_finished(component: &ComponentInspection, queue: Option<&TaskQueue>) -> bool {
    component.state == ComponentState::Current
        && queue.is_some_and(|queue| {
            queue
                .tasks
                .iter()
                .all(|task| task.status == TaskStatus::Completed)
        })
}

pub(super) fn run_inspection(
    inspection: &ProjectInspection,
    component: &ComponentInspection,
    queue: Option<&TaskQueue>,
) -> RunInspection {
    let Some(queue) = queue else {
        return RunInspection::default();
    };
    if inspection.state != ProjectState::Current
        || !matches!(
            component.state,
            ComponentState::Current | ComponentState::Blocked | ComponentState::Stale
        )
        || !component.recovery_blockers.is_empty()
        || inspection.vcs.repository_root.is_none()
    {
        return RunInspection::default();
    }
    let component_dir = component_directory(inspection, &component.path);
    task_commands::inspect_run(
        &TaskContext {
            project_dir: inspection.project_dir.clone(),
            component_dir,
            component_path: component.path.clone(),
        },
        queue,
        component.state != ComponentState::Stale && dependency_ready(queue).next().is_some(),
    )
}

pub(super) fn dependency_ready(queue: &TaskQueue) -> impl Iterator<Item = &Task> {
    crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(|task| task_commands::task_is_ready(task, &queue.tasks))
}

/// The compact task facts a status report presents: how much work is ready,
/// how much is done, and which tasks need attention. Itemizing ready work is
/// deliberately absent: reports summarize it as a count plus the next task.
pub(crate) struct QueueTaskFacts<'a> {
    /// Total visible tasks in the current phases.
    pub total: usize,
    /// Tasks in the completed state.
    pub completed: usize,
    /// Tasks that are dependency-ready (pending with completed dependencies).
    pub ready_count: usize,
    /// Tasks in the in-progress state.
    pub in_progress: usize,
    /// Blocked tasks in current-phase order.
    pub blocked: Vec<&'a Task>,
    /// Awaiting-decision tasks in current-phase order.
    pub awaiting: Vec<&'a Task>,
    /// The first dispatchable task, when execution is unblocked.
    pub next: Option<&'a Task>,
}

/// Collects the compact task facts for one component queue.
pub(crate) fn queue_task_facts<'a>(
    queue: &'a TaskQueue,
    run: &'a RunInspection,
) -> QueueTaskFacts<'a> {
    let visible = crate::task_queue::current_phases(&queue.tasks);
    QueueTaskFacts {
        total: visible.len(),
        completed: visible
            .iter()
            .filter(|task| task.status == TaskStatus::Completed)
            .count(),
        ready_count: visible
            .iter()
            .filter(|task| crate::task_commands::task_is_ready(task, &queue.tasks))
            .count(),
        in_progress: visible
            .iter()
            .filter(|task| task.status == TaskStatus::InProgress)
            .count(),
        blocked: visible
            .iter()
            .copied()
            .filter(|task| task.status == TaskStatus::Blocked)
            .collect(),
        awaiting: visible
            .iter()
            .copied()
            .filter(|task| task.status == TaskStatus::AwaitingDecision)
            .collect(),
        next: next_dispatch_task(queue, run),
    }
}

pub(crate) fn next_dispatch_task<'a>(
    queue: &'a TaskQueue,
    run: &RunInspection,
) -> Option<&'a Task> {
    dependency_ready(queue).find(|task| {
        !run.contract_holds.contains_key(task.public_id())
            && !run.handoff_holds.contains_key(task.public_id())
            && !run
                .checkpoint
                .as_ref()
                .is_some_and(CheckpointBlocker::blocks_run)
    })
}

#[derive(Clone)]
pub(super) enum ExecutionBlocker {
    Prerequisite(String),
    Policy {
        detail: String,
        tracking: bool,
    },
    Fence {
        detail: String,
        subject: String,
        archive: bool,
    },
}

impl ExecutionBlocker {
    pub(super) fn detail(&self) -> &str {
        match self {
            Self::Prerequisite(detail)
            | Self::Policy { detail, .. }
            | Self::Fence { detail, .. } => detail,
        }
    }
}

pub(super) fn execution_blocker(
    inspection: &ProjectInspection,
    component: &ComponentInspection,
    queue: Option<&TaskQueue>,
    execution_policy: &std::cell::OnceCell<Option<ExecutionBlocker>>,
) -> Option<ExecutionBlocker> {
    use crate::KvistError;
    use ExecutionBlocker::Prerequisite;

    if inspection.state != ProjectState::Current {
        return Some(Prerequisite(format!(
            "project is {}",
            inspection.state.name()
        )));
    }
    let Some(queue) = queue else {
        return Some(Prerequisite("task queue unavailable".into()));
    };
    if !matches!(
        component.state,
        ComponentState::Current | ComponentState::Blocked | ComponentState::Stale
    ) || !component.recovery_blockers.is_empty()
    {
        return Some(Prerequisite(format!(
            "component is {}",
            component.state.name()
        )));
    }
    let context = TaskContext {
        project_dir: inspection.project_dir.clone(),
        component_dir: component_directory(inspection, &component.path),
        component_path: component.path.clone(),
    };
    if let Err(error) = task_commands::inspect_execution_fence(&context, queue) {
        let detail = error.to_string();
        return Some(match error {
            KvistError::RepairFailed { reason } => ExecutionBlocker::Fence {
                detail: format!(
                    "{reason} Preview `{}`",
                    task_commands::attempt_archive_command(&component.path)
                ),
                subject: reason,
                archive: true,
            },
            KvistError::TaskQueueUnavailable { reason, .. } => ExecutionBlocker::Fence {
                detail,
                subject: reason,
                archive: false,
            },
            _ => ExecutionBlocker::Fence {
                subject: detail.clone(),
                detail,
                archive: false,
            },
        });
    }
    if !task_commands::runnable_component(component) {
        return Some(Prerequisite(format!(
            "component is {}",
            component.state.name()
        )));
    }
    let has_ready_work = dependency_ready(queue).next().is_some();
    if let Some(blocker) = inspection
        .toolchain
        .as_ref()
        .and_then(|state| state.blocker())
        && has_ready_work
    {
        return Some(Prerequisite(blocker.to_owned()));
    }
    if has_ready_work {
        return execution_policy
            .get_or_init(|| {
                task_commands::inspect_execution_policy(inspection)
                    .err()
                    .map(|error| ExecutionBlocker::Policy {
                        tracking: matches!(error, KvistError::TaskVcsNotCurrent { .. }),
                        detail: error.to_string(),
                    })
            })
            .clone();
    }
    None
}

pub(super) fn checkpoint_label(blocker: &CheckpointBlocker) -> &'static str {
    match blocker {
        CheckpointBlocker::UnassignedItem { .. } => "Checkpoint blocked: unassigned task",
        CheckpointBlocker::DirtyBaseline { .. } => "Checkpoint blocked: local edits",
        CheckpointBlocker::DirtyPublishingCheckout { .. } => {
            "Dispatch blocked: dirty publishing checkout"
        }
        CheckpointBlocker::DefinitionMismatch { .. } => {
            "Checkpoint blocked: task definitions changed"
        }
        CheckpointBlocker::Unavailable { .. } => "Checkpoint inspection unavailable",
        CheckpointBlocker::PendingCheckpoint { .. } => "Checkpoint blocked: publication pending",
        CheckpointBlocker::RetainedRecovery { .. } => "Retained run needs checkpoint recovery",
        CheckpointBlocker::Deferred => "Checkpoint deferred until component completion",
    }
}

pub(super) fn checkpoint_summary(blocker: &CheckpointBlocker) -> String {
    let label = checkpoint_label(blocker);
    match blocker {
        CheckpointBlocker::UnassignedItem { task_id } => format!("{label} ({task_id})"),
        _ => label.to_owned(),
    }
}

pub(super) fn contract_hold_summary(run: &RunInspection) -> Option<String> {
    let (task, _) = run.contract_holds.first_key_value()?;
    Some(if run.contract_holds.len() == 1 {
        format!("Contract test held: {task}")
    } else {
        format!(
            "{} contract tests held, including {task}",
            run.contract_holds.len()
        )
    })
}

pub(super) fn handoff_hold_summary(run: &RunInspection) -> Option<String> {
    let (task, _) = run.handoff_holds.first_key_value()?;
    Some(if run.handoff_holds.len() == 1 {
        format!("Verification handoff held: {task}")
    } else {
        format!(
            "{} verification handoffs held, including {task}",
            run.handoff_holds.len()
        )
    })
}

pub(super) fn checkpoint_guidance(blocker: &CheckpointBlocker, component: &Path) -> String {
    match blocker {
        CheckpointBlocker::UnassignedItem { .. } => "Review the task definition in TODOS.yaml and assign it to its delivery lifecycle. If it is independent work, define a separate delivery lifecycle. Alternatively, deliberately select task, component, or manual checkpointing and reapprove the execution policy.".to_owned(),
        CheckpointBlocker::DirtyBaseline { paths } => format!(
            "{}Review staged changes with `git diff --cached`, unstaged changes with `git diff`, and new files directly. Commit only intended baseline changes, or set drafts aside explicitly, then retry continuous execution.",
            if matches!(paths.as_slice(), [path] if path.staged && (path.path == "TODOS.yaml" || path.path.ends_with("/TODOS.yaml")))
            {
                format!(
                    "Run `{}` to check for a recoverable stale acceptance index entry. ",
                    task_commands::baseline_recovery_command(component)
                )
            } else {
                String::new()
            }
        ),
        CheckpointBlocker::DefinitionMismatch { .. } => format!(
            "Preview `{}` for normal recovery, or `{}` to retain the files in a replacement run. A Git commit alone does not clear this blocker. To reset one failed task without accepting its result, preview `kvist recover {} task TASK_ID`. Do not remove or edit the ledger.",
            task_commands::run_recovery_command(component),
            task_commands::keep_run_work_command(component),
            task_commands::decisions::component_argument(component),
        ),
        CheckpointBlocker::PendingCheckpoint { .. } => format!(
            "Run `{}` to preview publishing the exact prepared checkpoint. It is not published until you approve, and no work starts.",
            task_commands::run_recovery_command(component)
        ),
        CheckpointBlocker::RetainedRecovery { .. } => format!(
            "Preview `{}` to diagnose and reconcile the retained run without invoking the runner. Retry `kvist task run {}` to finalize without rerunning completed tasks. If reconciliation still fails, preview `{}` to retain the work in a replacement run.",
            task_commands::run_recovery_command(component),
            task_commands::decisions::component_argument(component),
            task_commands::keep_run_work_command(component)
        ),
        CheckpointBlocker::Deferred => "The run cannot attribute mixed changes to individual groups. Ready work can continue, but the next automatic checkpoint waits for the full queue to complete.".to_owned(),
        CheckpointBlocker::DirtyPublishingCheckout { .. } => "Review the listed paths and commit intended changes or set drafts aside separately; Kvist will not move them.".to_owned(),
        CheckpointBlocker::Unavailable { .. } => {
            format!(
                "Resolve the reported inspection error or run `{}` to diagnose retained run state. This is not a clean-baseline verdict.",
                task_commands::run_recovery_command(component)
            )
        }
    }
}

pub(super) fn checkpoint_path_state(staged: bool, worktree: bool) -> &'static str {
    match (staged, worktree) {
        (true, true) => "staged and worktree",
        (true, false) => "staged",
        (false, true) => "worktree",
        (false, false) => "unchanged",
    }
}

/// Collects the guidance entries for a parsed queue: each blocked task with
/// the exact non-executing command that reopens it, then each awaiting-decision task with a pointer to
/// the task-states help topic, because resuming one is a human decision.
fn guidance_entries(
    queue: &crate::task_queue::TaskQueue,
    component_path: &str,
) -> (Vec<GuidanceEntry>, Vec<GuidanceEntry>) {
    let mut blocked = Vec::new();
    for task in crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(|t| t.status == crate::task_queue::TaskStatus::Blocked)
    {
        let next = if crate::task_queue::dependencies_completed(task, &queue.tasks) {
            format!(
                "kvist task transition {component_path} {} pending",
                task.public_id()
            )
        } else {
            let n = crate::task_queue::incomplete_dependency_count(task, &queue.tasks);
            let unit = if n == 1 { "task" } else { "tasks" };
            format!(
                "kvist task transition {component_path} {} pending ({} dependency {unit} incomplete)",
                task.public_id(),
                n
            )
        };
        let next = format!(
            "{next}; inspect first: {}",
            crate::bark::blocked_decision_command(component_path, task.public_id())
        );
        let next = with_retry_guidance(next, component_path, task);
        blocked.push(GuidanceEntry {
            id: task.public_id().to_owned(),
            reason: guidance_reason(task),
            next,
        });
    }
    let mut decisions = Vec::new();
    for task in crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(|t| t.status == crate::task_queue::TaskStatus::AwaitingDecision)
    {
        decisions.push(GuidanceEntry {
            id: task.public_id().to_owned(),
            reason: guidance_reason(task),
            next: with_retry_guidance(format!(
                "human decision needed; kvist decision {} show {} (see 'kvist help task-states')",
                crate::task_commands::decisions::component_argument(std::path::Path::new(
                    component_path
                )),
                crate::task_commands::decisions::shell_token(task.public_id()),
            ), component_path, task),
        });
    }
    (blocked, decisions)
}

fn with_retry_guidance(
    next: String,
    component_path: &str,
    task: &crate::task_queue::Task,
) -> String {
    if task.recovery_state.is_some() {
        return next;
    }
    let retry = task_commands::task_retry_command(Path::new(component_path), task.public_id());
    format!("{next}; or preview retry without accepting: {retry}")
}

fn guidance_reason(task: &crate::task_queue::Task) -> String {
    let reason = first_line(task.blocked_reason.as_deref().unwrap_or(""));
    if task.item.is_some() {
        format!("{}: {reason}", task.phase_label())
    } else {
        reason.to_owned()
    }
}

/// Renders the text-report entries for blocked and decision tasks.
fn render_text_entries(blocked: &[GuidanceEntry], decisions: &[GuidanceEntry]) -> Option<String> {
    if blocked.is_empty() && decisions.is_empty() {
        return None;
    }
    let mut text = String::new();
    for entry in blocked {
        text.push_str(&format!(
            "\n  blocked: {}\n    reason: {}\n    next: {}",
            entry.id, entry.reason, entry.next
        ));
    }
    for entry in decisions {
        text.push_str(&format!(
            "\n  decision: {}\n    reason: {}\n    next: {}",
            entry.id, entry.reason, entry.next
        ));
    }
    Some(text)
}

/// Renders the overview entries for blocked and decision tasks under the box.
fn render_overview_entries(
    blocked: &[GuidanceEntry],
    decisions: &[GuidanceEntry],
) -> Option<String> {
    if blocked.is_empty() && decisions.is_empty() {
        return None;
    }
    let mut text = String::new();
    for entry in blocked {
        text.push_str(&format!("│    Blocked:   {}\n", entry.id));
        text.push_str(&format!("│               reason: {}\n", entry.reason));
        text.push_str(&format!("│               next:   {}\n", entry.next));
    }
    for entry in decisions {
        text.push_str(&format!("│    Decisions: {}\n", entry.id));
        text.push_str(&format!("│               reason: {}\n", entry.reason));
        text.push_str(&format!("│               next:   {}\n", entry.next));
    }
    Some(text)
}

/// Keeps detailed recovery evidence out of compact status rows.
pub(super) fn first_line(value: &str) -> &str {
    value.lines().next().unwrap_or("").trim()
}

fn render_json(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    let mut output = String::from("{\"format_version\":1,\"project_path\":");
    json_string(&mut output, &inspection.project_dir.to_string_lossy());
    output.push_str(",\"project_state\":");
    json_string(&mut output, inspection.state.name());
    output.push_str(",\"component_root\":");
    match &inspection.component_root {
        Some(component_root) => json_string(&mut output, &component_root.to_string_lossy()),
        None => output.push_str("null"),
    }
    output.push_str(",\"root_artifacts\":[");
    let mut rendered_any_root_artifact = false;
    for artifact in &inspection.artifacts {
        if rendered_any_root_artifact {
            output.push(',');
        }
        output.push_str("{\"path\":");
        json_string(&mut output, &artifact.path);
        output.push_str(",\"status\":");
        json_string(&mut output, &artifact.status);
        output.push('}');
        rendered_any_root_artifact = true;
    }
    output.push_str("],\"root_diagnostic\":");
    match &inspection.root_diagnostic {
        Some(diagnostic) => json_string(&mut output, diagnostic),
        None => output.push_str("null"),
    }
    output.push_str(",\"guidance\":");
    json_string(&mut output, &inspection.guidance);
    if let Some(toolchain) = &inspection.toolchain {
        output.push_str(",\"toolchain\":");
        output.push_str(&serde_json::json!(toolchain).to_string());
    }
    output.push_str(",\"components\":[");
    let mut rendered_any = false;
    let execution_policy = std::cell::OnceCell::new();
    for component in &inspection.components {
        let queue = read_component_queue(inspection, component);
        let execution = execution_blocker(
            inspection,
            component,
            queue.as_ref().ok(),
            &execution_policy,
        );
        let run = run_inspection(inspection, component, queue.as_ref().ok());
        if unfinished
            && execution.is_none()
            && run.checkpoint.is_none()
            && is_finished(component, queue.as_ref().ok())
        {
            continue;
        }
        if rendered_any {
            output.push(',');
        }
        append_component_json(
            &mut output,
            component,
            only_documents,
            only_impls,
            &run,
            execution.as_ref().map(ExecutionBlocker::detail),
        );
        rendered_any = true;
    }
    output.push_str("],\"discovery_error\":");
    match &inspection.discovery_error {
        Some(error) => json_string(&mut output, error),
        None => output.push_str("null"),
    }
    output.push_str(",\"conversion\":");
    match &inspection.conversion {
        Some(conversion) => {
            output.push_str("{\"state\":");
            json_string(&mut output, conversion.state.name());
            if let Some(diagnostic) = &conversion.diagnostic {
                output.push_str(",\"diagnostic\":");
                json_string(&mut output, diagnostic);
            }
            output.push('}');
        }
        None => output.push_str("null"),
    }
    output.push('}');
    output
}

fn append_component_json(
    output: &mut String,
    component: &ComponentInspection,
    only_documents: bool,
    only_impls: bool,
    run: &RunInspection,
    execution: Option<&str>,
) {
    output.push_str("{\"path\":");
    json_string(output, &component.path.to_string_lossy());
    output.push_str(",\"state\":");
    json_string(output, component.state.name());
    if let Some(execution) = execution {
        output.push_str(",\"execution_blocker\":");
        json_string(output, execution);
    }
    output.push_str(",\"artifacts\":[");
    let mut rendered_any_artifact = false;
    for artifact in &component.artifacts {
        if only_documents
            && !matches!(
                artifact.path,
                "REQUIREMENTS.md" | "CONTRACT.md" | "DESIGN.md"
            )
        {
            continue;
        }
        if only_impls && artifact.path != "IMPL.md" {
            continue;
        }
        if rendered_any_artifact {
            output.push(',');
        }
        output.push_str("{\"path\":");
        json_string(output, artifact.path);
        output.push_str(",\"state\":");
        json_string(output, artifact.state.name());
        output.push('}');
        rendered_any_artifact = true;
    }
    output.push_str("],\"revalidation_causes\":[");
    if !only_impls {
        for (index, cause) in component.revalidation_causes.iter().enumerate() {
            if index > 0 {
                output.push(',');
            }
            append_cause_json(output, cause);
        }
    }
    output.push_str("],\"recovery_blockers\":[");
    for (index, path) in component.recovery_blockers.iter().enumerate() {
        if index > 0 {
            output.push(',');
        }
        json_string(output, path);
    }
    output.push(']');
    if let Some(checkpoint) = &run.checkpoint {
        output.push_str(",\"checkpoint\":");
        output.push_str(
            &serde_json::json!({
                "blocker": checkpoint,
                "guidance": checkpoint_guidance(checkpoint, &component.path),
            })
            .to_string(),
        );
    }
    if !run.contract_holds.is_empty() {
        output.push_str(",\"contract_holds\":");
        output.push_str(&serde_json::json!(&run.contract_holds).to_string());
    }
    if !run.handoff_holds.is_empty() {
        output.push_str(",\"handoff_holds\":");
        output.push_str(&serde_json::json!(&run.handoff_holds).to_string());
    }
    output.push('}');
}

fn append_cause_json(output: &mut String, cause: &RevalidationCause) {
    output.push_str("{\"kind\":");
    json_string(output, staleness_kind_name(cause.kind));
    output.push_str(",\"path\":");
    json_string(output, &cause.path);
    output.push_str(",\"expected_revision\":");
    json_string(output, &cause.expected_revision);
    output.push_str(",\"observed_revision\":");
    json_string(output, &cause.observed_revision);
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
            '\0'..='\u{1f}' => {
                use std::fmt::Write;

                let _ = write!(output, "\\u{:04x}", character as u32);
            }
            _ => output.push(character),
        }
    }
    output.push('"');
}

fn escape_text(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len());
    for character in value.chars() {
        match character {
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            '\0'..='\u{1f}' | '\u{7f}' => {
                use std::fmt::Write;

                let _ = write!(escaped, "\\u{:04x}", character as u32);
            }
            _ => escaped.push(character),
        }
    }
    escaped
}

fn staleness_kind_name(kind: StalenessCauseKind) -> &'static str {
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

/// Renders a human-oriented overview of the project, including component states,
/// compact document summaries, task progress, and next tasks.
pub fn render_overview(inspection: &ProjectInspection) -> String {
    let mut output = String::new();
    output.push_str("╭── Project Status ───────────────────────────────────────────────\n");
    output.push_str(&format!(
        "│  Project:  {} ({})\n",
        inspection.project_dir.display(),
        inspection.state.name()
    ));
    if let Some(diagnostic) = inspection
        .toolchain
        .as_ref()
        .and_then(|state| state.diagnostic.as_deref())
    {
        output.push_str(&format!("│  {}\n", escape_text(diagnostic)));
    }

    let mut total_tasks = 0;
    let mut total_completed = 0;
    let mut total_in_progress = 0;
    let mut total_pending = 0;
    let mut total_blocked = 0;
    let mut total_awaiting = 0;

    struct CompSummary {
        path: String,
        state: &'static str,
        docs_summary: String,
        tasks_summary: Option<String>,
        next_task: Option<(String, String)>,
        stale_details: Option<String>,
        guidance: Option<String>,
        blocked_details: Option<String>,
        execution: Option<String>,
        notice: Option<String>,
    }

    let mut comp_summaries = Vec::new();
    let execution_policy = std::cell::OnceCell::new();
    for component in &inspection.components {
        let comp_path_str = component.path.to_string_lossy().into_owned();
        let state_name = component.state.name();

        let total_artifacts = component.artifacts.len();
        let valid_artifacts = component
            .artifacts
            .iter()
            .filter(|a| a.state.name() == "valid")
            .count();

        let docs_summary = if total_artifacts > 0 && valid_artifacts == total_artifacts {
            format!("all valid ({valid_artifacts}/{total_artifacts})")
        } else {
            let invalid_or_missing: Vec<String> = component
                .artifacts
                .iter()
                .filter(|a| a.state.name() != "valid")
                .map(|a| format!("{}: {}", a.path, a.state.name()))
                .collect();
            if invalid_or_missing.is_empty() {
                "none".to_owned()
            } else {
                format!(
                    "{valid_artifacts}/{total_artifacts} valid (issues: {})",
                    invalid_or_missing.join(", ")
                )
            }
        };

        let queue = read_component_queue(inspection, component);
        let execution = execution_blocker(
            inspection,
            component,
            queue.as_ref().ok(),
            &execution_policy,
        )
        .map(|blocker| blocker.detail().to_owned());
        let run = run_inspection(inspection, component, queue.as_ref().ok());
        let notice = run
            .checkpoint
            .as_ref()
            .filter(|diagnostic| !diagnostic.blocks_run())
            .map(checkpoint_summary)
            .into_iter()
            .chain(contract_hold_summary(&run))
            .chain(handoff_hold_summary(&run))
            .collect::<Vec<_>>();
        let notice = (!notice.is_empty()).then(|| notice.join("; "));
        let execution = match (
            execution,
            run.checkpoint
                .as_ref()
                .filter(|blocker| blocker.blocks_run()),
        ) {
            (execution, None) => execution,
            (execution, Some(checkpoint)) => {
                let mut reason = format!(
                    "{}. {}",
                    checkpoint_summary(checkpoint),
                    checkpoint_guidance(checkpoint, &component.path)
                );
                if let Some(execution) = execution {
                    reason = format!("{execution} {reason}");
                }
                Some(reason)
            }
        };
        let (tasks_summary, next_task, blocked_entries, decision_entries) = if let Ok(queue) = queue
        {
            let visible = crate::task_queue::current_phases(&queue.tasks);
            let comp_total = visible.len();
            let comp_completed = visible
                .iter()
                .filter(|t| t.status == crate::task_queue::TaskStatus::Completed)
                .count();
            let comp_in_progress = visible
                .iter()
                .filter(|t| t.status == crate::task_queue::TaskStatus::InProgress)
                .count();
            let comp_pending = visible
                .iter()
                .filter(|t| t.status == crate::task_queue::TaskStatus::Pending)
                .count();
            let comp_blocked = visible
                .iter()
                .filter(|t| t.status == crate::task_queue::TaskStatus::Blocked)
                .count();
            let comp_awaiting = visible
                .iter()
                .filter(|t| t.status == crate::task_queue::TaskStatus::AwaitingDecision)
                .count();

            total_tasks += comp_total;
            total_completed += comp_completed;
            total_in_progress += comp_in_progress;
            total_pending += comp_pending;
            total_blocked += comp_blocked;
            total_awaiting += comp_awaiting;

            let pct = (comp_completed * 100)
                .checked_div(comp_total)
                .unwrap_or(100);
            let mut detail_parts = Vec::new();
            if comp_in_progress > 0 {
                detail_parts.push(format!("{comp_in_progress} in-progress"));
            }
            if comp_pending > 0 {
                detail_parts.push(format!("{comp_pending} pending"));
            }
            if comp_blocked > 0 {
                detail_parts.push(format!("{comp_blocked} blocked"));
            }
            if comp_awaiting > 0 {
                detail_parts.push(format!("{comp_awaiting} awaiting-decision"));
            }

            let summary = if detail_parts.is_empty() {
                format!("{comp_completed}/{comp_total} completed ({pct}%)")
            } else {
                format!(
                    "{comp_completed}/{comp_total} completed ({pct}%) [{}]",
                    detail_parts.join(", ")
                )
            };

            let next = execution
                .is_none()
                .then(|| next_dispatch_task(&queue, &run))
                .flatten()
                .map(|t| (t.public_id().to_owned(), t.title.clone()));

            let (blocked_entries, decision_entries) = guidance_entries(&queue, &comp_path_str);

            (Some(summary), next, blocked_entries, decision_entries)
        } else {
            (None, None, Vec::new(), Vec::new())
        };

        // For stale components, show exactly what changed (expected vs
        // observed revision per document) plus a concrete diff command, so
        // the user can review before re-accepting.
        let stale_details = matches!(component.state, ComponentState::Stale)
            .then(|| {
                let mut lines = Vec::new();
                for cause in &component.revalidation_causes {
                    lines.push(format!("│    Changed:   {}\n", cause.path));
                    // The per-document details keep the report's left border
                    // and align under the changed document's name.
                    lines.push(format!(
                        "│               expected  {}\n",
                        short_revision(&cause.expected_revision)
                    ));
                    lines.push(format!(
                        "│               observed  {}\n",
                        short_revision(&cause.observed_revision)
                    ));
                    let diff_path = normalize_relative_path(&{
                        let comp_rel = match &inspection.component_root {
                            Some(root) if root != Path::new(".") => root.join(&component.path),
                            _ => component.path.clone(),
                        };
                        comp_rel.join(&cause.path)
                    })
                    .to_string_lossy()
                    .into_owned();
                    lines.push(format!(
                        "│               (under Git: git diff HEAD -- {})\n",
                        diff_path
                    ));
                }
                lines.join("")
            })
            .filter(|details| !details.is_empty());

        let guidance = match component.state {
            ComponentState::Stale => Some(format!(
                "Review the changed documents above, then run 'kvist component accept {comp_path_str}'"
            )),
            ComponentState::Blocked => Some(if component.recovery_blockers.is_empty() {
                "Resolve the blocked tasks below; 'kvist help task-states' explains each state and its resolution.".to_owned()
            } else {
                format!(
                    "Resolve recovery placeholders in {}; then review and accept the component. Blocked task records, if any, also require explicit resolution.",
                    component.recovery_blockers.join(", ")
                )
            }),
            ComponentState::Invalid => Some(format!(
                "Run 'kvist repair' to canonicalize a parseable queue; 'kvist doctor' shows artifact-level detail for {comp_path_str}."
            )),
            ComponentState::Missing => Some(format!(
                "Run 'kvist component new {comp_path_str}' to create missing templates."
            )),
            ComponentState::UnsupportedVersion => Some(format!(
                "Upgrade or adapt the unsupported artifact versions in {comp_path_str}."
            )),
            ComponentState::Current => None,
        };

        let blocked_details = render_overview_entries(&blocked_entries, &decision_entries);

        comp_summaries.push(CompSummary {
            path: comp_path_str,
            state: state_name,
            docs_summary,
            tasks_summary,
            next_task,
            stale_details,
            guidance,
            blocked_details,
            execution,
            notice,
        });
    }

    let overall_pct = (total_completed * 100)
        .checked_div(total_tasks)
        .unwrap_or(100);
    let mut overall_details = Vec::new();
    if total_in_progress > 0 {
        overall_details.push(format!("{total_in_progress} in-progress"));
    }
    if total_pending > 0 {
        overall_details.push(format!("{total_pending} pending"));
    }
    if total_blocked > 0 {
        overall_details.push(format!("{total_blocked} blocked"));
    }
    if total_awaiting > 0 {
        overall_details.push(format!("{total_awaiting} awaiting-decision"));
    }
    let details_suffix = if overall_details.is_empty() {
        String::new()
    } else {
        format!(" [{}]", overall_details.join(", "))
    };
    output.push_str(&format!(
        "│  Progress: {} components · {}/{} tasks completed ({}%){}\n",
        inspection.components.len(),
        total_completed,
        total_tasks,
        overall_pct,
        details_suffix
    ));

    // A non-current project state is never shown bare: name the offending
    // artifacts with their reasons and the concrete unblocking action.
    if inspection.state != ProjectState::Current {
        output.push_str("│\n");
        output.push_str("│  Project issues:\n");
        if let Some(diagnostic) = &inspection.root_diagnostic {
            output.push_str(&format!("│    diagnostic: {}\n", diagnostic));
        }
        for artifact in inspection
            .artifacts
            .iter()
            .filter(|artifact| !artifact.is_valid() || artifact.is_blocked())
        {
            output.push_str(&format!("│    {}: {}\n", artifact.path, artifact.status));
        }
        if let Some(error) = &inspection.discovery_error {
            output.push_str(&format!("│    discovery-error: {}\n", error));
        }
        output.push_str(&format!(
            "│    Action:    {}\n",
            project_action_line(inspection)
        ));
    }

    for comp in comp_summaries {
        output.push_str("│\n");
        output.push_str(&format!("│  Component: {}\n", comp.path));
        output.push_str(&format!("│    State:     {}\n", comp.state));
        output.push_str(&format!("│    Documents: {}\n", comp.docs_summary));
        if let Some(tasks) = comp.tasks_summary {
            output.push_str(&format!("│    Tasks:     {}\n", tasks));
        }
        if let Some(reason) = comp.execution {
            output.push_str(&format!(
                "│    Execution unavailable: {}\n",
                escape_text(&reason)
            ));
        } else if comp.next_task.is_none() {
            output.push_str("│    No ready task.\n");
        }
        if let Some((next_id, next_title)) = comp.next_task {
            output.push_str(&format!(
                "│    Next task: {} (\"{}\")\n",
                next_id, next_title
            ));
        }
        if let Some(notice) = comp.notice {
            output.push_str(&format!("│    Checkpoint: {notice}\n"));
        }
        if let Some(details) = comp.stale_details {
            output.push_str(&details);
        }
        if let Some(hint) = comp.guidance {
            output.push_str(&format!("│    Action:    {}\n", hint));
        }
        if let Some(details) = comp.blocked_details {
            output.push_str(&details);
        }
    }

    output.push_str("╰─────────────────────────────────────────────────────────────────");
    output
}

/// Shortens a `sha256:<64 hex>` revision for overview display.
fn short_revision(revision: &str) -> String {
    match revision.strip_prefix("sha256:") {
        Some(hex) if hex.len() > 12 => format!("sha256:{}…", &hex[..12]),
        _ => revision.to_owned(),
    }
}

/// Collapses `.` and `..` segments in a relative path for display.
fn normalize_relative_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            std::path::Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push("..");
                }
            }
            std::path::Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }
    normalized
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_state::{ComponentArtifactInspection, ComponentArtifactState};
    use crate::vcs::VcsInspection;
    use std::fs;

    #[test]
    fn first_diagnostic_leads_with_the_failing_test_not_the_narrative() {
        let reason = "Authoring finished; public contract tests failed. Failing test: contract_x. assertion failed\n\
                      Stdout:\nFailing libtest cases (1 observed):\n- contract_x panicked at tests/contract.rs:42:5: assertion failed";
        assert_eq!(
            first_diagnostic(reason).as_deref(),
            Some("contract_x panicked at tests/contract.rs:42:5: assertion failed")
        );
        assert_eq!(
            first_diagnostic("error[E0631]: type mismatch\n  --> tests/x.rs:9:3").as_deref(),
            None,
            "a bare error line without a location is not yet a diagnostic"
        );
        assert_eq!(
            first_diagnostic("error[E0631]: type mismatch --> tests/x.rs:9:3").as_deref(),
            Some("error[E0631]: type mismatch --> tests/x.rs:9:3")
        );
        assert_eq!(first_diagnostic("plain narrative, no diagnostic"), None);
    }

    fn inspection_with_component(dir: &Path, component: ComponentInspection) -> ProjectInspection {
        ProjectInspection {
            project_dir: dir.to_owned(),
            state: ProjectState::Invalid,
            artifacts: Vec::new(),
            root_diagnostic: None,
            vcs: VcsInspection {
                vcs: None,
                repository_root: None,
                artifacts: Vec::new(),
                summary: String::new(),
                diagnostic: None,
            },
            toolchain: None,
            guidance: String::new(),
            component_root: None,
            components: vec![component],
            discovery_error: None,
            conversion: None,
        }
    }

    fn stale_component() -> ComponentInspection {
        ComponentInspection {
            path: PathBuf::from("comp"),
            state: ComponentState::Stale,
            artifacts: vec![ComponentArtifactInspection {
                path: "REQUIREMENTS.md",
                state: ComponentArtifactState::Valid,
            }],
            revalidation_causes: vec![RevalidationCause {
                kind: StalenessCauseKind::ComponentRequirementsRevisionChanged,
                path: "REQUIREMENTS.md".to_owned(),
                expected_revision: format!("sha256:{}", "a".repeat(64)),
                observed_revision: format!("sha256:{}", "b".repeat(64)),
            }],
            context_issue: None,
            recovery_blockers: Vec::new(),
        }
    }

    #[test]
    fn status_leaves_a_live_task_lock_and_git_index_untouched() {
        use std::process::Command;

        let project = tempfile::tempdir().unwrap();
        crate::init::initialize(project.path()).unwrap();
        for args in [&["init", "--quiet"][..], &["add", "."][..]] {
            let output = Command::new("git")
                .current_dir(project.path())
                .args(args)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        }
        let component = project.path().join("src");
        let queue = component.join("TODOS.yaml");
        let index = project.path().join(".git/index");
        let index_lock = index.with_extension("lock");
        let queue_before = fs::read(&queue).unwrap();
        let index_before = fs::read(&index).unwrap();
        fs::write(&index_lock, b"concurrent Git writer").unwrap();
        let task_lock = task_commands::lock_for_repair(project.path(), &component).unwrap();

        let inspection = crate::project_state::inspect(project.path()).unwrap();
        assert_eq!(
            inspection.vcs.summary,
            "all required durable artifacts are tracked"
        );
        for report in [
            render_summary_markdown(&inspection, false),
            render(&inspection, StatusFormat::Text, false, false, false),
            render(&inspection, StatusFormat::Json, false, false, false),
        ] {
            assert!(
                report.contains("a retained task lock prevents a new run"),
                "{report}"
            );
        }
        task_commands::revalidate_repair_lock(&task_lock).unwrap();
        assert_eq!(fs::read(queue).unwrap(), queue_before);
        assert_eq!(fs::read(index).unwrap(), index_before);
        assert_eq!(fs::read(index_lock).unwrap(), b"concurrent Git writer");
        task_commands::release_repair_lock(task_lock).unwrap();
    }

    #[test]
    fn overview_change_details_are_bordered_and_aligned() {
        let inspection = inspection_with_component(Path::new("/proj"), stale_component());
        let text = render_overview(&inspection);
        let lines: Vec<&str> = text.lines().collect();
        // No line of the overview floats outside the report's left border.
        for line in &lines {
            assert!(
                line.starts_with('│') || line.starts_with('╭') || line.starts_with('╰'),
                "unbordered line: {line:?}"
            );
        }
        // The per-document details align under the changed document's name
        // (`Changed:` value column: 15 spaces after the border).
        assert!(lines.contains(&"│    Changed:   REQUIREMENTS.md"));
        assert!(lines.contains(&"│               expected  sha256:aaaaaaaaaaaa…"));
        assert!(lines.contains(&"│               observed  sha256:bbbbbbbbbbbb…"));
        assert!(
            lines.contains(&"│               (under Git: git diff HEAD -- comp/REQUIREMENTS.md)")
        );
    }

    fn queue_with_blocked_reason(reason: &str) -> String {
        format!(
            r#"schema_version: 1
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
    status: blocked
    depends_on: []
    requirements: []
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: "{reason}"
    recovery_state: null
"#
        )
    }

    #[test]
    fn overview_blocked_reason_is_shown_in_full() {
        let dir = tempfile::tempdir().unwrap();
        let component = dir.path().join("comp");
        fs::create_dir_all(&component).unwrap();
        let reason = "agent execution exceeded the combined output limit while contacting the local model gateway.";
        fs::write(
            component.join("TODOS.yaml"),
            queue_with_blocked_reason(reason),
        )
        .unwrap();
        let blocked = ComponentInspection {
            path: PathBuf::from("comp"),
            state: ComponentState::Blocked,
            artifacts: stale_component().artifacts,
            revalidation_causes: Vec::new(),
            context_issue: None,
            recovery_blockers: Vec::new(),
        };
        let inspection = inspection_with_component(dir.path(), blocked);
        let text = render_overview(&inspection);
        // The reason is shown in full: no ellipsis truncation anywhere.
        assert!(!text.contains('…'), "reason was truncated: {text}");
        assert!(
            text.contains(&format!("│               reason: {reason}")),
            "full reason missing: {text}"
        );
        assert!(text.contains("│               next:   kvist task transition comp a pending"));
    }

    #[test]
    fn short_revision_truncates_long_sha256_revisions() {
        assert_eq!(
            short_revision("sha256:1234567890abcdef1234567890abcdef1234567890abcdef1234567890abcd"),
            "sha256:1234567890ab…"
        );
        assert_eq!(short_revision("sha256:abc"), "sha256:abc");
        assert_eq!(short_revision(""), "");
    }

    #[test]
    fn normalize_relative_path_collapses_dot_segments() {
        assert_eq!(
            normalize_relative_path(Path::new("src/ordinary/../../CONTRACT.md")),
            PathBuf::from("CONTRACT.md")
        );
        assert_eq!(
            normalize_relative_path(Path::new("src/maerg/REQUIREMENTS.md")),
            PathBuf::from("src/maerg/REQUIREMENTS.md")
        );
        assert_eq!(
            normalize_relative_path(Path::new("..")),
            PathBuf::from("..")
        );
    }

    #[test]
    fn retained_run_status_directs_operators_to_recover_run() {
        let blocker = CheckpointBlocker::RetainedRecovery {
            reason: "All tasks completed, but the retained run still needs finalization.".into(),
        };
        let guidance = checkpoint_guidance(&blocker, Path::new("src"));
        // REQ-RUN-RECOVERY: status must direct operators to run recovery when
        // retained state prevents ordinary continuous execution.
        assert!(
            guidance.contains("`kvist recover src run`"),
            "retained-run status must name the recovery command: {guidance}"
        );
        assert!(
            guidance.contains("without invoking the runner"),
            "recovery is a diagnosis, not an execution entry point: {guidance}"
        );
        // The existing retry and keep-work guidance is preserved.
        assert!(guidance.contains("kvist task run src"), "{guidance}");
        assert!(
            guidance.contains("kvist recover src run --keep-work"),
            "{guidance}"
        );
    }

    /// DESIGN.md#continuous-run-recovery: a dirty baseline that is only the
    /// staged queue entry gets direct guidance toward the exact baseline
    /// recovery flow; a dirty source path must not suggest it.
    #[test]
    fn dirty_baseline_guidance_names_baseline_recovery_only_for_a_staged_queue_entry() {
        use crate::task_commands::DirtyPath;

        let queue_only = CheckpointBlocker::DirtyBaseline {
            paths: vec![DirtyPath {
                path: "src/TODOS.yaml".to_owned(),
                staged: true,
                worktree: false,
            }],
        };
        let guidance = checkpoint_guidance(&queue_only, Path::new("."));
        assert!(
            guidance.contains("`kvist recover . baseline`"),
            "a staged queue entry must direct operators to baseline recovery: {guidance}"
        );
        assert!(
            guidance.contains("git diff --cached"),
            "ordinary dirty-baseline guidance is preserved: {guidance}"
        );

        let worktree_only = CheckpointBlocker::DirtyBaseline {
            paths: vec![DirtyPath {
                path: "src/main.rs".to_owned(),
                staged: false,
                worktree: true,
            }],
        };
        let guidance = checkpoint_guidance(&worktree_only, Path::new("."));
        assert!(
            !guidance.contains("kvist recover"),
            "a dirty worktree path is not a stale acceptance index entry: {guidance}"
        );
        assert!(guidance.contains("git diff --cached"), "{guidance}");
    }
}
