//! Deterministic, read-only project status rendering.

use std::path::{Path, PathBuf};

use crate::{
    project_state::{ComponentInspection, ComponentState, ProjectInspection, ProjectState},
    task_commands::{self, CheckpointBlocker, RunInspection, TaskContext},
    task_queue::{StalenessCauseKind, Task, TaskQueue, TaskStatus},
};

/// Inspects one task in one component, read-only and guard-free:
/// no capture, no locks, no inference. This is the inspection
/// surface for blocked and other non-decision tasks, so a fenced or
/// in-progress task elsewhere in the component cannot hide the
/// diagnostic for this one. The report leads with the first
/// diagnostic (the failing test or compile error, not the whole
/// nested verification transcript) and names the recovery command
/// for the task's class: retry, reopen, decide, or disposition.
/// The canonical value is one compact JSON line; prose fields
/// (`first_diagnostic`, `reason`, `brief`, `rationale`) are the
/// Markdown Bark renders, and `next` and `retry` are the commands
/// to run.
///
/// With `debug`, the value also carries the task's retained run
/// evidence under `runs` (attempt timings, turns, tool-call counts
/// by category, token totals and speeds, compactions, and the
/// disposition of every attempt), a `blocker` classification of
/// what stopped it, and an `artifacts` map naming where its logs,
/// journals, attention brief, and shelf live. Without `debug` the
/// value stays as lean as before, plus only the compact `runs`
/// totals and the artifact paths, so a human can always see where
/// to look.
pub fn render_task_value(
    project_dir: &Path,
    component: &Path,
    task_id: &str,
    debug: bool,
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
    let mut value = serde_json::json!({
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
    });
    // Retained run evidence: always the compact totals, and the
    // full per-attempt detail under `--debug`. This is pure
    // evidence reading; nothing here can start or block a run.
    let runs = crate::status_diagnostics::task_runs(&component_dir, &task.id);
    if debug {
        value["runs"] = runs.clone();
    } else if let Some(totals) = runs.get("totals").filter(|totals| !totals.is_null()) {
        value["runs"] = serde_json::json!({
            "attempts": runs.get("attempts").cloned().unwrap_or(serde_json::json!(0)),
            "totals": totals,
        });
    }
    // What stopped this task, classified from the durable state
    // alone. A blocked task is a failure with a diagnostic; an
    // awaiting-decision task names the decision surface; a pending
    // task is only waiting on dependencies.
    value["blocker"] = serde_json::json!(blocker_summary(task));
    // Where the evidence lives, so a human never has to guess.
    let mut artifacts = serde_json::json!({
        "attempt_journal": crate::status_diagnostics::attempt_journal(&component_dir, &task.id),
        "attention_brief": crate::status_diagnostics::attention_brief(&component_dir, &task.id),
        "verification_logs": crate::status_diagnostics::verification_logs(&component_dir, &task.id),
    });
    if let Some(latest) = runs.get("latest").filter(|latest| !latest.is_null()) {
        artifacts["trajectory"] = latest
            .get("trajectory")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        artifacts["events"] = latest
            .get("events")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
        artifacts["log"] = latest
            .get("log")
            .cloned()
            .unwrap_or(serde_json::Value::Null);
    }
    // The shelf, when this phase belongs to a delivery item. The
    // shelf command is the authenticated inspection surface; this
    // only names it, it does not read the receipt.
    if let Some(item) = &task.item {
        artifacts["shelf"] = serde_json::json!({
            "item": item,
            "inspect": format!("kvist shelf {component_arg} show {item}"),
            "diff": format!("kvist shelf {component_arg} diff {item}"),
        });
    }
    value["artifacts"] = artifacts;
    Ok(value)
}

/// Classifies why a task is not advancing, from its durable
/// state and blocked reason alone. The classification is a
/// description of the evidence, not a diagnosis of its cause:
/// `verification` means the reason names a failing check,
/// `decision` means a human decision is pending, and `waiting`
/// means the task is simply not ready yet.
fn blocker_summary(task: &Task) -> serde_json::Value {
    match task.status {
        TaskStatus::Blocked => {
            let reason = task.blocked_reason.as_deref().unwrap_or("");
            let kind = if reason.contains("verification")
                || reason.contains("clippy")
                || reason.contains("cargo test")
                || reason.contains("cargo clippy")
            {
                "verification"
            } else if reason.contains("verification hold") {
                "verification-hold"
            } else if reason.contains("decision") {
                "decision"
            } else {
                "failure"
            };
            serde_json::json!({
                "kind": kind,
                "state": "blocked",
                "detail": reason.lines().next().unwrap_or("").trim(),
            })
        }
        TaskStatus::AwaitingDecision => serde_json::json!({
            "kind": "decision",
            "state": "awaiting-decision",
            "detail": "one or more impactful, uncovered decisions must be resolved before this task can continue",
        }),
        TaskStatus::InProgress => serde_json::json!({
            "kind": "in-progress",
            "state": "in-progress",
            "detail": "an attempt is in progress or fenced",
        }),
        TaskStatus::Pending => serde_json::json!({
            "kind": "waiting",
            "state": "pending",
            "detail": "dependencies not yet complete",
        }),
        TaskStatus::Completed => serde_json::json!({
            "kind": "none",
            "state": "completed",
            "detail": "completed",
        }),
    }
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

/// Builds the canonical status value: the single dataset every
/// presentation renders. The binary emits it as one compact JSON
/// line; Bark renders it through Blad in the selected format.
/// The level of detail is a property of the *scope*:
///
/// - Level 1 (`kvist status`, no component): one row per component —
///   state, task counts, next task, and a short execution-blocker
///   label only. No task reasons, no hold/checkpoint bodies, no
///   diagnostics. This is an overview, not a dump.
/// - Level 2 (`kvist status COMPONENT`): the level-1 row plus the
///   component's unfinished tasks, each with state and a one-line
///   reason. Full reasons and diagnostics stay at level 3.
/// - Level 3 (`kvist status COMPONENT TASK`): one task's full
///   diagnostic, reason, and next steps (see [`render_task_value`]).
///
/// `verbose` adds the exhaustive artifact/hold/checkpoint `detail`
/// at levels 1 and 2. A bare `kvist status` therefore stays short by
/// construction, and the full `stderr`/`stdout` content of a task's
/// verification is never inlined above level 3. Intent-document
/// validity is *not* part of this value: that is `kvist validate`'s
/// job, and status only surfaces the component states that follow
/// from it. Root-artifact and VCS tracking detail likewise belongs
/// to `validate`/`doctor`, not to the status overview.
///
/// The returned value carries `status`, `command`, `format_version`,
/// `project_path`, `project_state`, `component_root`, and `summary`
/// (component rows plus, at level 2, attention items). When
/// `verbose` is set it also carries `detail` with the exhaustive
/// per-component artifact, hold, and checkpoint record.
pub fn render_status_value(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
    verbose: bool,
    scoped: bool,
) -> serde_json::Value {
    status_value(
        inspection,
        only_documents,
        only_impls,
        unfinished,
        verbose,
        scoped,
        false,
    )
}

pub(crate) fn krona_status_value(inspection: &ProjectInspection) -> serde_json::Value {
    status_value(inspection, false, false, false, false, false, true)
}

fn status_value(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
    verbose: bool,
    scoped: bool,
    explicit_queue_state: bool,
) -> serde_json::Value {
    // The overview value is deliberately lean: project identity and
    // state, one row per component, and (level 2) attention items.
    // Root diagnostics, discovery errors, and guidance belong to the
    // verbose `detail` record, not to every bare `kvist status`.
    let mut value = serde_json::json!({
        "status": "success",
        "command": "status",
        "format_version": 1,
        "project_path": inspection.project_dir.to_string_lossy(),
        "project_state": inspection.state.name(),
        "component_root": inspection.component_root.as_ref().map(|root| root.to_string_lossy().into_owned()),
    });
    if verbose {
        // The exhaustive record: artifacts, revalidation causes,
        // holds, and checkpoints, built from the same inspection.
        value["detail"] = render_detail_value(inspection, only_documents, only_impls, unfinished);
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
        let context = crate::task_commands::TaskContext {
            project_dir: inspection.project_dir.clone(),
            component_dir: component_directory(inspection, &component.path),
            component_path: component.path.clone(),
        };
        let facts = queue
            .as_ref()
            .ok()
            .map(|queue| queue_task_facts(&context, queue, &run));
        let (total, completed, ready_count, in_progress) =
            facts.as_ref().map_or((0, 0, 0, 0), |facts| {
                (
                    facts.total,
                    facts.completed,
                    facts.ready_count,
                    facts.in_progress,
                )
            });
        // `next` is only suggested when execution is actually
        // available: a blocked component or a gated execution
        // policy must not advertise a dispatchable task.
        let next = if execution.is_some() {
            None
        } else {
            facts
                .as_ref()
                .and_then(|facts| facts.next.map(|task| task.public_id()))
        };
        let blocked: Vec<&Task> = facts
            .as_ref()
            .map_or(Vec::new(), |facts| facts.blocked.clone());
        let awaiting: Vec<&Task> = facts
            .as_ref()
            .map_or(Vec::new(), |facts| facts.awaiting.clone());
        // Level 1 shows only a short label for an execution blocker;
        // the full disposition text (which embeds attempt evidence)
        // belongs to level 3 / `--verbose`. The kind is always
        // present so every format can name the blocker class.
        let execution_blocker = execution.as_ref().map(|blocker| {
            serde_json::json!({
                "kind": blocker.kind(),
                "label": blocker.label(),
            })
        });
        let mut row = serde_json::json!({
            "path": component.path.to_string_lossy(),
            "state": component.state.name(),
            "total": total,
            "completed": completed,
            "ready_count": ready_count,
            "in_progress": in_progress,
            "stuck_count": blocked.len(),
            "ask_count": awaiting.len(),
            "next": next,
            "execution_blocker": execution_blocker,
            // A checkpoint hold is visible as a short label at level 1;
            // its body and guidance are level-2/verbose detail.
            "checkpoint": run.checkpoint.as_ref().map(|blocker| serde_json::json!({
                "blocker": checkpoint_label(blocker),
            })),
        });
        if explicit_queue_state {
            row["queue_available"] = serde_json::json!(queue.is_ok());
            if queue.is_err() {
                for name in [
                    "total",
                    "completed",
                    "ready_count",
                    "in_progress",
                    "stuck_count",
                    "ask_count",
                    "next",
                ] {
                    row[name] = serde_json::Value::Null;
                }
            }
        }
        if scoped {
            // Level 2: list the component's unfinished tasks with a
            // one-line reason each. Full reasons stay at level 3.
            let tasks: Vec<serde_json::Value> = queue
                .as_ref()
                .ok()
                .map(|queue| {
                    crate::task_queue::current_phases(&queue.tasks)
                        .into_iter()
                        .filter(|task| task.status != TaskStatus::Completed)
                        .map(|task| {
                            serde_json::json!({
                                "task": task.public_id(),
                                "state": crate::task_queue::visible_status(task, crate::bark::status_label(task.status)),
                                "reason": first_line(task.blocked_reason.as_deref().unwrap_or("")),
                            })
                        })
                        .collect()
                })
                .unwrap_or_default();
            row["tasks"] = serde_json::json!(tasks);
            if let Some(blocker) = &run.checkpoint {
                row["checkpoint"] = serde_json::json!({
                    "blocker": blocker,
                    "guidance": checkpoint_guidance(blocker, &component.path),
                });
            }
        }
        components.push(row);
        // Attention is a level-2 surface: one line per blocked or
        // awaiting-decision task, with the first line of the reason
        // only. At level 1 the counts in the component row carry the
        // signal; the task-level detail lives in `status COMPONENT`.
        if scoped {
            for task in blocked.iter().chain(&awaiting) {
                attention.push(serde_json::json!({
                    "component": component.path.to_string_lossy(),
                    "task": task.public_id(),
                    "state": crate::task_queue::visible_status(task, crate::bark::status_label(task.status)),
                    "reason": first_line(task.blocked_reason.as_deref().unwrap_or("no reason recorded")),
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
    }
    value["summary"] = serde_json::json!({
        "components": components,
        "attention": attention,
        "rationale": if scoped {
            "One row for the component, one line per unfinished task; full diagnostics are at `kvist status COMPONENT TASK` and `--verbose` adds artifact, hold, and checkpoint detail."
        } else {
            "One row per component only; use `kvist status COMPONENT` for the component's tasks and `kvist status COMPONENT TASK` for full diagnostics."
        },
    });
    value
}

/// Resolves a component-root-relative component path against the project.
pub(crate) fn component_directory(
    inspection: &ProjectInspection,
    component_path: &Path,
) -> PathBuf {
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
    if inspection.global_state() != ProjectState::Current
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
    context: &crate::task_commands::TaskContext,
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
        // `ready_count` is the dispatchable count: the tasks a run
        // would actually start, by the one predicate the drain
        // uses. Dependency-ready tasks held by a contract/handoff
        // hold or a blocking checkpoint are not counted, so status
        // never advertises work execution would refuse.
        ready_count: crate::task_commands::dispatchable_tasks(context, queue, run).len(),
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
        next: next_dispatch_task(context, queue, run),
    }
}

pub(crate) fn next_dispatch_task<'a>(
    context: &crate::task_commands::TaskContext,
    queue: &'a TaskQueue,
    run: &RunInspection,
) -> Option<&'a Task> {
    crate::task_commands::dispatchable_tasks(context, queue, run)
        .into_iter()
        .next()
}

/// Why execution is unavailable for a component. The `kind` is
/// part of the canonical status value so the Markdown rendering
/// can tailor its action without re-inspecting; `detail` is the
/// full disposition text, which only the verbose `detail` record
/// and level 3 carry.
#[derive(Clone)]
pub(super) enum ExecutionBlocker {
    Prerequisite(String),
    Policy { detail: String, tracking: bool },
    Fence { detail: String, archive: bool },
}

impl ExecutionBlocker {
    pub(super) fn detail(&self) -> &str {
        match self {
            Self::Prerequisite(detail)
            | Self::Policy { detail, .. }
            | Self::Fence { detail, .. } => detail,
        }
    }

    /// The one-line label for compact rows: the first line of the
    /// detail, truncated, with the recovery command appended when
    /// the detail names one (a fence's preview command is the
    /// action the row exists to surface). The full disposition
    /// text (which embeds attempt evidence) belongs to level 3 /
    /// `--verbose` only.
    pub(super) fn label(&self) -> String {
        let first = first_line(self.detail());
        let trimmed: String = first.chars().take(140).collect();
        let mut label = if first.chars().count() > 140 {
            format!("{trimmed}…")
        } else {
            trimmed
        };
        if let Some(command) = recovery_command_in(self.detail()) {
            label.push_str(&format!(" Preview `{command}`"));
        }
        label
    }

    /// The stable kind name carried in the canonical value.
    pub(super) fn kind(&self) -> &'static str {
        match self {
            Self::Prerequisite(_) => "prerequisite",
            Self::Policy { tracking, .. } => {
                if *tracking {
                    "policy-tracking"
                } else {
                    "policy"
                }
            }
            Self::Fence { archive, .. } => {
                if *archive {
                    "fence-archive"
                } else {
                    "fence"
                }
            }
        }
    }
}

/// Extracts the first `kvist recover …` command named in a blocker
/// detail, for compact labels. Returns `None` when the detail names
/// no recovery command.
fn recovery_command_in(detail: &str) -> Option<String> {
    detail
        .split('`')
        .filter(|segment| segment.trim_start().starts_with("kvist recover"))
        .map(str::trim)
        .next()
        .map(str::to_owned)
}

pub(super) fn execution_blocker(
    inspection: &ProjectInspection,
    component: &ComponentInspection,
    queue: Option<&TaskQueue>,
    execution_policy: &std::cell::OnceCell<Option<ExecutionBlocker>>,
) -> Option<ExecutionBlocker> {
    use crate::KvistError;
    use ExecutionBlocker::Prerequisite;

    let global_state = inspection.global_state();
    if global_state != ProjectState::Current {
        return Some(Prerequisite(format!("project is {}", global_state.name())));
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
                archive: true,
            },
            KvistError::TaskQueueUnavailable { .. } => ExecutionBlocker::Fence {
                detail,
                archive: false,
            },
            _ => ExecutionBlocker::Fence {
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
        if let Err(error) = task_commands::check_durable_tracking(inspection, &component.path) {
            return Some(ExecutionBlocker::Policy {
                detail: error.to_string(),
                tracking: true,
            });
        }
        return execution_policy
            .get_or_init(|| {
                task_commands::inspect_execution_policy(&inspection.project_dir)
                    .err()
                    .map(|error| ExecutionBlocker::Policy {
                        tracking: false,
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
/// Keeps detailed recovery evidence out of compact status rows.
pub(super) fn first_line(value: &str) -> &str {
    value.lines().next().unwrap_or("").trim()
}

/// The exhaustive detail record carried under `detail` when
/// `verbose` is set: root artifacts and diagnostics, toolchain and
/// conversion state, and per-component artifacts, revalidation
/// causes, holds, and checkpoints. This is the `doctor` view; the
/// overview value never embeds it.
fn render_detail_value(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> serde_json::Value {
    let mut value = serde_json::json!({
        "format_version": 1,
        "project_path": inspection.project_dir.to_string_lossy(),
        "project_state": inspection.state.name(),
        "component_root": inspection.component_root.as_ref().map(|root| root.to_string_lossy().into_owned()),
        "root_artifacts": inspection.artifacts.iter().map(|artifact| serde_json::json!({
            "path": artifact.path,
            "status": artifact.status,
        })).collect::<Vec<_>>(),
        "root_diagnostic": inspection.root_diagnostic.clone(),
        "guidance": inspection.guidance.clone(),
        "discovery_error": inspection.discovery_error.clone(),
        // The VCS tracking inspection is part of the doctor record:
        // `kvist doctor` is where an operator reads whether durable
        // artifacts are tracked, and dropping it here made the
        // inspection invisible to every JSON consumer.
        "vcs": serde_json::json!({
            "vcs": inspection.vcs.vcs,
            "repository_root": inspection.vcs.repository_root.as_ref().map(|root| root.to_string_lossy().into_owned()),
            "summary": inspection.vcs.summary,
            "diagnostic": inspection.vcs.diagnostic,
            "artifacts": inspection.vcs.artifacts.iter().map(|artifact| serde_json::json!({
                "path": artifact.path.to_string_lossy(),
                "state": artifact.state.description(),
            })).collect::<Vec<_>>(),
        }),
        "conversion": inspection.conversion.as_ref().map(|conversion| {
            let mut record = serde_json::json!({ "state": conversion.state.name() });
            if let Some(diagnostic) = &conversion.diagnostic {
                record["diagnostic"] = serde_json::json!(diagnostic);
            }
            record
        }),
    });
    if let Some(toolchain) = &inspection.toolchain {
        value["toolchain"] = serde_json::to_value(toolchain).unwrap_or(serde_json::Value::Null);
    }
    let mut components = Vec::new();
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
        let mut record = serde_json::json!({
            "path": component.path.to_string_lossy(),
            "state": component.state.name(),
            "artifacts": component.artifacts.iter().filter(|artifact| {
                (!only_documents || matches!(
                    artifact.path,
                    "REQUIREMENTS.md" | "CONTRACT.md" | "DESIGN.md"
                )) && (!only_impls || artifact.path == "IMPL.md")
            }).map(|artifact| serde_json::json!({
                "path": artifact.path,
                "state": artifact.state.name(),
            })).collect::<Vec<_>>(),
            "revalidation_causes": if only_impls {
                Vec::new()
            } else {
                component.revalidation_causes.iter().map(|cause| serde_json::json!({
                    "kind": staleness_kind_name(cause.kind),
                    "path": cause.path,
                    "expected_revision": cause.expected_revision,
                    "observed_revision": cause.observed_revision,
                })).collect()
            },
            "recovery_blockers": component.recovery_blockers.clone(),
        });
        if let Some(blocker) = &execution {
            record["execution_blocker"] = serde_json::json!({
                "kind": blocker.kind(),
                "detail": blocker.detail(),
            });
        }
        if let Some(checkpoint) = &run.checkpoint {
            record["checkpoint"] = serde_json::json!({
                "blocker": checkpoint,
                "guidance": checkpoint_guidance(checkpoint, &component.path),
            });
        }
        if !run.contract_holds.is_empty() {
            record["contract_holds"] =
                serde_json::to_value(&run.contract_holds).unwrap_or(serde_json::Value::Null);
        }
        if !run.handoff_holds.is_empty() {
            record["handoff_holds"] =
                serde_json::to_value(&run.handoff_holds).unwrap_or(serde_json::Value::Null);
        }
        // Attention tasks at detail level: blocked and
        // awaiting-decision tasks with their full reason and the
        // exact next command. Level 1/2 carry only first lines;
        // the full reason is detail (and level 3) material.
        if let Ok(queue) = &queue {
            let context = crate::task_commands::TaskContext {
                project_dir: inspection.project_dir.clone(),
                component_dir: component_directory(inspection, &component.path),
                component_path: component.path.clone(),
            };
            let facts = queue_task_facts(&context, queue, &run);
            let attention: Vec<serde_json::Value> = facts
                .blocked
                .iter()
                .chain(&facts.awaiting)
                .map(|task| {
                    serde_json::json!({
                        "task": task.public_id(),
                        "state": crate::task_queue::visible_status(task, crate::bark::status_label(task.status)),
                        "reason": task.blocked_reason.as_deref().unwrap_or("no reason recorded"),
                        "next": detail_next_command(&component.path, task, &queue.tasks),
                    })
                })
                .collect();
            if !attention.is_empty() {
                record["attention"] = serde_json::json!(attention);
            }
        }
        // DESIGN.md internal-structure drift: top-level `src/` modules
        // absent from the DESIGN.md listing. Advisory only: the
        // documents stay valid, but a compliance review should not
        // have to rediscover the topology. Only at detail level, and
        // only when the artifact filter includes DESIGN.md.
        if !only_impls {
            let component_dir =
                inspection
                    .project_dir
                    .join(crate::project_state::component_relative_dir(
                        inspection,
                        &component.path,
                    ));
            if let Some(missing) = design_structure_drift(&component_dir) {
                record["design_structure_drift"] = serde_json::json!(missing);
            }
        }
        components.push(record);
    }
    value["components"] = serde_json::json!(components);
    value
}

/// The exact next command for a blocked or awaiting-decision task
/// at detail level: reopening a blocked task (naming incomplete
/// dependencies), or the decision command for an awaiting one.
fn detail_next_command(component: &Path, task: &Task, tasks: &[Task]) -> String {
    let argument = crate::task_commands::decisions::component_argument(component);
    match task.status {
        TaskStatus::AwaitingDecision => format!(
            "kvist decision {argument} show {}",
            crate::task_commands::decisions::shell_token(task.public_id())
        ),
        TaskStatus::Blocked => {
            if crate::task_queue::dependencies_completed(task, tasks) {
                format!(
                    "kvist task transition {argument} {} pending",
                    task.public_id()
                )
            } else {
                let n = crate::task_queue::incomplete_dependency_count(task, tasks);
                let unit = if n == 1 { "task" } else { "tasks" };
                format!(
                    "kvist task transition {argument} {} pending ({} dependency {unit} incomplete)",
                    task.public_id(),
                    n
                )
            }
        }
        _ => format!(
            "kvist status {argument} {}",
            crate::task_commands::decisions::shell_token(task.public_id())
        ),
    }
}

/// Whether a DESIGN.md "Internal structure" section lists a
/// top-level module. A listing counts when the section names the
/// module by its path (`src/runtime/`, `src/agent.rs`, `src/agent`)
/// or by its backticked bare name in an area table
/// (`` `task_commands` ``). Bare prose mentions do not count: the
/// word "runtime" appears in almost every design, and crediting it
/// would hide exactly the drift this lint exists to surface.
fn design_mentions_module(section: &str, name: &str) -> bool {
    let lower = section.to_ascii_lowercase();
    let stem = name.trim_end_matches(".rs").to_ascii_lowercase();
    lower.contains(&format!("src/{stem}")) || lower.contains(&format!("`{stem}`"))
}

/// DESIGN.md drift lint: a top-level `src/<name>.rs` file or
/// `src/<name>/` directory that is not mentioned at all in the
/// DESIGN.md "Internal structure" section. This catches whole
/// subsystems that grew without a design update (for example
/// `src/runtime/` in sav, which existed for months before its
/// DESIGN.md listed it), while leaving fine-grained listings —
/// area tables, directory groups — to the component's own style.
fn design_structure_drift(component_dir: &Path) -> Option<Vec<String>> {
    let design = std::fs::read_to_string(component_dir.join("DESIGN.md")).ok()?;
    let section = design
        .split("## Internal structure")
        .nth(1)?
        .split("\n## ")
        .next()
        .unwrap_or_default();
    let src = component_dir.join("src");
    let mut missing = Vec::new();
    let entries = std::fs::read_dir(&src).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_module = entry.path().is_file()
            && name.ends_with(".rs")
            && name != "main.rs"
            && name != "lib.rs";
        let is_dir = entry.path().is_dir();
        if (is_module || is_dir) && !design_mentions_module(section, &name) {
            missing.push(format!("src/{name}"));
        }
    }
    (!missing.is_empty()).then(|| {
        missing.sort();
        missing
    })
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project_state::{
        ComponentArtifactInspection, ComponentArtifactState, RevalidationCause,
    };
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
        let value = render_status_value(&inspection, false, false, false, true, false);
        let detail = serde_json::to_string(&value).unwrap();
        assert!(
            detail.contains("a retained task lock prevents a new run"),
            "{detail}"
        );
        task_commands::revalidate_repair_lock(&task_lock).unwrap();
        assert_eq!(fs::read(queue).unwrap(), queue_before);
        assert_eq!(fs::read(index).unwrap(), index_before);
        assert_eq!(fs::read(index_lock).unwrap(), b"concurrent Git writer");
        task_commands::release_repair_lock(task_lock).unwrap();
    }

    #[test]
    fn stale_change_details_carry_expected_and_observed_revisions() {
        let inspection = inspection_with_component(Path::new("/proj"), stale_component());
        let value = render_status_value(&inspection, false, false, false, true, false);
        let detail = serde_json::to_string(&value).unwrap();
        assert!(
            detail.contains(
                "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
            ),
            "{detail}"
        );
        assert!(
            detail.contains(
                "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
            ),
            "{detail}"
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
    fn blocked_reason_is_shown_in_full_in_the_value() {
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
        let value = render_status_value(&inspection, false, false, false, true, false);
        let detail = serde_json::to_string(&value).unwrap();
        // The reason is carried in full: no ellipsis truncation anywhere.
        assert!(!detail.contains('…'), "reason was truncated: {detail}");
        assert!(detail.contains(reason), "full reason missing: {detail}");
        assert!(
            detail.contains("kvist task transition comp a pending"),
            "{detail}"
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

#[cfg(test)]
mod drift_tests {
    use super::*;

    #[test]
    fn design_mentions_module_matches_listings_not_prose() {
        let section = "- `src/runtime/`: host-neutral runtime.\n\
                       - `src/agent`: agent integration.\n\
                       | Area | Modules |\n| `task_commands`, `sandbox` | queue |\n\
                       The runtime talks to the model.";
        assert!(design_mentions_module(section, "runtime"));
        assert!(design_mentions_module(section, "agent.rs"));
        assert!(design_mentions_module(section, "task_commands"));
        assert!(!design_mentions_module(section, "wizard"));
        assert!(!design_mentions_module(
            "The runtime talks to the model.",
            "runtime"
        ));
    }

    #[test]
    fn design_structure_drift_reports_unlisted_modules() {
        let root = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/lib.rs"), "").unwrap();
        std::fs::write(root.path().join("src/known.rs"), "").unwrap();
        std::fs::create_dir(root.path().join("src/unlisted")).unwrap();
        std::fs::write(
            root.path().join("DESIGN.md"),
            "# Design\n\n## Internal structure\n\n- `src/known.rs`: known.\n\n## Next\n",
        )
        .unwrap();
        assert_eq!(
            design_structure_drift(root.path()),
            Some(vec!["src/unlisted".to_owned()])
        );
        assert_eq!(design_structure_drift(&root.path().join("missing")), None);
    }
}
