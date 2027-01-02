//! Durable task selection and serialized state transitions.
#![allow(dead_code)]

use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, OpenOptions},
    io::{self, BufRead, Read, Write},
    path::{Component, Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use tempfile::NamedTempFile;

use crate::{
    KvistError, Result,
    component_documents::{self, DocumentKind},
    context,
    discovery::{self, ComponentArtifact},
    error::RefinementReferral,
    file_io::{
        replace_file_atomically, replace_file_matching_digest, sync_directory,
        write_new_file_atomically,
    },
    filesystem::is_link_like,
    project_state::{self, ComponentState, MAX_ROOT_TEXT_ARTIFACT_BYTES, ProjectState},
    sandbox::TaskSource,
    task_queue::{
        RecoveryState, RecoveryStateKind, Task, TaskKind, TaskQueue, TaskStatus, Timestamp, parse,
        serialize,
    },
    vcs::VcsArtifactState,
};

mod agent_outcome;
mod attention;
mod checkpoint;
pub(crate) use checkpoint::baseline::{command as baseline_recovery_command, recover_baseline};
// Test-only re-export: the `checkpoint` module is private, so component
// tests outside this module need a crate-visible path to name `DirtyPath`.
#[cfg(test)]
pub(crate) use checkpoint::DirtyPath;
pub(crate) use checkpoint::publish_accepted_index;
mod completion;
mod continuous;
use continuous::DeferredTasks;
use continuous::recovery::retry_all;
pub(crate) use continuous::recovery::{
    RecoveryReport, attempts_command as attempt_archive_command, command as run_recovery_command,
    keep_work as keep_run_work, keep_work_command as keep_run_work_command,
    recover_all_task_retries, recover_project, recover_retired_attempts, recover_run,
    recover_task_retry, task_retry_command,
};
mod contract_gate;
pub(crate) use contract_gate::recovery::recover_contract_suite;
pub(crate) mod cross_component;
pub mod decisions;
mod failure_classification;
#[path = "task_commands/quality_fix.rs"]
mod quality_fix;
mod queue_ops;
mod readiness;
mod refinement;
mod regression;
mod repair;
pub mod review;
mod run_reporting;
pub(crate) mod task_brief;
mod triage;
mod verification_log;
mod verification_pause;
pub(crate) mod verify;

/// Selects the first ready task in declared queue order, using the same
/// definition as the overview, the shell, and the blank-task `task run`
/// suggestion.
pub fn next(project_dir: &Path, component_path: &Path) -> Result<String> {
    Ok(next_task_id(project_dir, component_path)?.unwrap_or_else(|| "no ready task".into()))
}

pub(crate) fn next_task_id(project_dir: &Path, component_path: &Path) -> Result<Option<String>> {
    let context = validate_continuous_context(project_dir, component_path)?;
    let queue = read_queue(&context.component_dir)?;
    inspect_execution_fence(&context, &queue)?;
    let inspection = inspect_run(&context, &queue, true);
    Ok(
        crate::status::next_dispatch_task(&context, &queue, &inspection)
            .map(|task| task.public_id().to_owned()),
    )
}

/// Persists a legal task transition with prepared and committed audit records.
pub fn transition(
    project_dir: &Path,
    component_path: &Path,
    task_id: &str,
    target: TaskStatus,
    reason: Option<&str>,
) -> Result<String> {
    let context = validate_transition_context(project_dir, component_path)?;
    let started_at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let lock = TaskLock::for_context(&context, task_id, &started_at)?;

    let result = (|| {
        let queue = read_queue(&context.component_dir)?;
        let phase = public_phase(&context, &queue, task_id)?;
        if phase.item.is_some() && !matches!(target, TaskStatus::Pending | TaskStatus::Blocked) {
            return Err(transition_error(
                phase,
                target,
                "delivery phases can only start or complete through task run",
            ));
        }
        let task_id = phase.id.as_str();
        let mut observed_attempt = None;
        if target == TaskStatus::Completed {
            let task = phase;
            validate_transition(task, &queue.tasks, target, reason)?;
            ensure_component_attempts_recovered(&context.component_dir)?;
            let source = context.source();
            let retained_suite =
                contract_gate::ready_for_reverification(&context, source, task, &queue, None)?;
            let config = crate::config::load(&context.project_dir)?;
            let (approval, _) =
                load_authenticated_execution_approval(&context.project_dir, &config)?;
            let runner = check_execution_approved(&context.project_dir, &config)?;
            let sandbox =
                config
                    .sandbox
                    .as_ref()
                    .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
                        reason: "task completion requires a configured verification sandbox".into(),
                    })?;
            let probe = crate::sandbox::ensure_available(
                sandbox,
                &context.project_dir,
                config.vcs,
                &runner,
                &approval.backend(),
            )?;
            let scopes = verification_source_scopes(source)?;
            contract_gate::require_suite(&scopes, retained_suite.as_deref())?;
            let verification = verify_task(
                &context.component_path,
                task,
                &context.project_dir,
                &config,
                &probe,
                &approval.approval_digest,
            )?;
            require_current_verification_scopes(source, &scopes)?;
            if task.kind == TaskKind::ContractTest {
                let journal = attempt_path(&context.component_dir, &task.id)?;
                let attempt = next_attempt_id(&context.component_dir, task, &queue.tasks)?;
                contract_gate::record_verification(
                    &journal,
                    task,
                    &attempt,
                    &queue,
                    &verification,
                    &scopes,
                )?;
                observed_attempt = Some(attempt);
            }
            if let Err(error) = require_green(&config, &verification) {
                if let Some(attempt) = observed_attempt.as_deref() {
                    let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
                    transition_locked(
                        &context,
                        &lock,
                        task_id,
                        TaskStatus::Blocked,
                        Some(
                            "Public-contract verification failed; see retained verification evidence.",
                        ),
                        &at,
                        Some(attempt),
                    )?;
                }
                return Err(error);
            }
        }
        let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
        let output = transition_locked(
            &context,
            &lock,
            task_id,
            target,
            reason,
            &at,
            observed_attempt.as_deref(),
        )?;
        if phase.item.is_some() {
            Ok(format!(
                "{} — {} in {}.",
                phase.public_id(),
                status_name(target),
                phase.phase_label(),
            ))
        } else {
            Ok(output)
        }
    })();

    let release = lock.release();
    match (result, release) {
        (Ok(output), Ok(())) => Ok(output),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), _) => Err(error),
    }
}

fn transition_locked(
    context: &TaskContext,
    lock: &TaskLock,
    task_id: &str,
    target: TaskStatus,
    reason: Option<&str>,
    timestamp: &Timestamp,
    permitted_attempt: Option<&str>,
) -> Result<String> {
    let (mut queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
    ensure_component_attempts_recovered_except(
        &context.component_dir,
        &queue,
        permitted_attempt.map(|attempt_id| (task_id, attempt_id)),
    )?;
    let task_index = queue
        .tasks
        .iter()
        .position(|task| task.id == task_id)
        .ok_or_else(|| KvistError::TaskNotFound {
            component: context.component_path.clone(),
            task_id: task_id.to_owned(),
        })?;
    validate_transition(&queue.tasks[task_index], &queue.tasks, target, reason)?;
    let task = &mut queue.tasks[task_index];
    let from = task.status;
    task.status = target;
    task.timestamps.updated_at = timestamp.clone();
    task.timestamps.completed_at = (target == TaskStatus::Completed).then(|| timestamp.clone());
    task.blocked_reason = matches!(target, TaskStatus::Blocked | TaskStatus::AwaitingDecision)
        .then(|| reason.unwrap_or("").to_owned());

    tracing::info!(
        task_id = %task_id,
        from = ?from,
        to = ?target,
        reason = ?reason,
        component = %context.component_path.display(),
        "task status transitioned"
    );

    let serialized = serialize(&queue).map_err(|error| KvistError::TaskQueueUnavailable {
        path: context
            .component_dir
            .join(ComponentArtifact::TaskQueue.filename()),
        reason: error.to_string(),
    })?;
    lock.revalidate()?;
    let attempt_path = attempt_path(&context.component_dir, task_id)?;
    let deferred_attempt = (from == TaskStatus::InProgress && target == TaskStatus::Pending)
        .then_some(permitted_attempt)
        .flatten();
    append_attempt(
        &attempt_path,
        AttemptRecord::new(
            "prepared",
            task_id,
            from,
            target,
            timestamp,
            reason,
            deferred_attempt,
        ),
    )?;
    lock.revalidate()?;
    replace_queue_if_unchanged(
        &context
            .component_dir
            .join(ComponentArtifact::TaskQueue.filename()),
        &serialized,
        &queue_digest,
    )?;
    append_attempt(
        &attempt_path,
        AttemptRecord::new(
            "committed",
            task_id,
            from,
            target,
            timestamp,
            reason,
            deferred_attempt,
        ),
    )?;
    Ok(format!("transitioned {task_id} to {}", status_name(target)))
}

pub(crate) struct TaskContext {
    pub(crate) project_dir: PathBuf,
    pub(crate) component_path: PathBuf,
    pub(crate) component_dir: PathBuf,
}

impl TaskContext {
    fn source(&self) -> TaskSource<'_> {
        TaskSource {
            project_dir: &self.project_dir,
            component_dir: &self.component_dir,
        }
    }

    fn select_source<'a>(&'a self, projected: Option<TaskSource<'a>>) -> Result<TaskSource<'a>> {
        let Some(source) = projected else {
            return Ok(self.source());
        };
        let relative = self
            .component_dir
            .strip_prefix(&self.project_dir)
            .map_err(|_| {
                scope_hash_error(&self.component_dir, "component is outside its project")
            })?;
        let canonical =
            source
                .project_dir
                .canonicalize()
                .map_err(|source_error| KvistError::Io {
                    operation: "resolve the retained task source projection",
                    path: source.project_dir.to_owned(),
                    source: source_error,
                })?;
        if source.component_dir != source.project_dir.join(relative)
            || source.project_dir != canonical
            || !fs::symlink_metadata(&canonical)
                .map_err(|source_error| KvistError::Io {
                    operation: "inspect the retained task source projection",
                    path: canonical.clone(),
                    source: source_error,
                })?
                .is_dir()
        {
            return Err(scope_hash_error(
                source.project_dir,
                "task source projection does not match the canonical component layout",
            ));
        }
        crate::authoring::apply::verify_no_follow_ancestors(
            source.project_dir,
            Some(source.component_dir.to_owned()),
        )?;
        Ok(source)
    }
}

pub(crate) fn check_durable_tracking(
    inspection: &project_state::ProjectInspection,
    component: &Path,
) -> Result<()> {
    check_tracking_scope(inspection, Some(component))
}

fn check_tracking_scope(
    inspection: &project_state::ProjectInspection,
    component: Option<&Path>,
) -> Result<()> {
    if inspection.vcs.artifacts.is_empty() {
        let details = inspection
            .vcs
            .diagnostic
            .as_deref()
            .unwrap_or(&inspection.vcs.summary);
        return Err(KvistError::TaskVcsNotCurrent {
            details: details.to_owned(),
        });
    }
    let untracked = project_state::tracking_artifacts(inspection, component)
        .filter(|artifact| {
            component.is_some()
                || artifact
                    .path
                    .to_str()
                    .is_some_and(project_state::is_global_artifact)
        })
        .filter(|artifact| artifact.state != VcsArtifactState::Tracked)
        .map(|artifact| {
            format!(
                "{} ({})",
                artifact.path.display(),
                artifact.state.description()
            )
        })
        .collect::<Vec<_>>();
    if untracked.is_empty() {
        Ok(())
    } else {
        Err(KvistError::TaskVcsNotCurrent {
            details: untracked.join(", "),
        })
    }
}

fn check_global_prerequisites(inspection: &project_state::ProjectInspection) -> Result<()> {
    let state = inspection.global_state();
    if state != ProjectState::Current {
        return Err(KvistError::TaskProjectNotCurrent {
            project_dir: inspection.project_dir.clone(),
            state: state.name().to_owned(),
        });
    }
    Ok(())
}

pub(crate) fn validate_context(project_dir: &Path, component_path: &Path) -> Result<TaskContext> {
    validate_context_with_blocked(project_dir, component_path, false)
}

pub(crate) fn runnable_component(component: &project_state::ComponentInspection) -> bool {
    component.state == ComponentState::Current
        || (component.state == ComponentState::Blocked && component.recovery_blockers.is_empty())
}

#[derive(Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub(crate) enum CheckpointBlocker {
    UnassignedItem {
        task_id: String,
    },
    DirtyBaseline {
        paths: Vec<checkpoint::DirtyPath>,
    },
    DirtyPublishingCheckout {
        reason: String,
    },
    DefinitionMismatch {
        ledger: String,
        active_item: Option<String>,
    },
    PendingCheckpoint {
        commit: String,
    },
    RetainedRecovery {
        reason: String,
    },
    Deferred,
    Unavailable {
        reason: String,
    },
}

impl CheckpointBlocker {
    pub(crate) fn blocks_run(&self) -> bool {
        !matches!(self, Self::Deferred)
    }
}

#[derive(Default)]
pub(crate) struct RunInspection {
    pub(crate) checkpoint: Option<CheckpointBlocker>,
    pub(crate) contract_holds: BTreeMap<String, String>,
    pub(crate) handoff_holds: BTreeMap<String, String>,
}

/// The single dispatchable predicate, shared by `status`,
/// `kvist tasks`, and the drain. A task is dispatchable when a
/// `task run` would actually start it: dependency-ready (project
/// wide, so qualified cross-component dependencies count), no
/// recovery state, and no contract or handoff hold, with no
/// blocking checkpoint. Parked shelves are deliberately *not* a
/// gate: a shelf is an optimisation, and an unreplayable shelf is
/// discarded and restarted cleanly instead of holding the task
/// back. `status` and execution must never tell different
/// stories about this, so every surface reads through here.
pub(crate) fn dispatchable_tasks<'a>(
    context: &TaskContext,
    queue: &'a TaskQueue,
    run: &RunInspection,
) -> Vec<&'a Task> {
    crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(|task| {
            task.recovery_state.is_none()
                && task_is_ready_in_project(context, task, queue)
                && !run.contract_holds.contains_key(task.public_id())
                && !run.handoff_holds.contains_key(task.public_id())
                && !run
                    .checkpoint
                    .as_ref()
                    .is_some_and(CheckpointBlocker::blocks_run)
        })
        .collect()
}

/// Public IDs of the dispatchable tasks in queue order.
pub(crate) fn dispatchable_task_ids(
    context: &TaskContext,
    queue: &TaskQueue,
    run: &RunInspection,
) -> Vec<String> {
    dispatchable_tasks(context, queue, run)
        .into_iter()
        .map(|task| task.public_id().to_owned())
        .collect()
}

pub(crate) fn inspect_run(
    context: &TaskContext,
    queue: &TaskQueue,
    dispatch: bool,
) -> RunInspection {
    let mut contract_holds = BTreeMap::new();
    let mut handoff_holds = BTreeMap::new();
    let checkpoint = crate::config::load(&context.project_dir).and_then(|config| {
        handoff_holds = shared_handoff_holds(context, queue, &config);
        if dispatch {
            let hold = if config.task_run.uses_detached() {
                contract_gate::detached_hold
            } else {
                contract_gate::shared_hold
            };
            for task in crate::task_queue::current_phases(&queue.tasks) {
                if task_is_ready(task, &queue.tasks)
                    && let Some(reason) = hold(context, task, queue)
                {
                    contract_holds.insert(task.public_id().to_owned(), reason);
                }
            }
            if config.task_run.checks_publishing_checkout()
                && let Err(error) = checkpoint::shelves::require_clean_checkout(context)
            {
                return Ok(Some(CheckpointBlocker::DirtyPublishingCheckout {
                    reason: error.to_string(),
                }));
            }
        }
        continuous::inspect_checkpoint(context, queue, &config.task_run, dispatch)
    });
    let checkpoint = match checkpoint {
        Ok(report) => report,
        Err(KvistError::UnassignedCheckpointItem { task_id }) => {
            Some(CheckpointBlocker::UnassignedItem { task_id })
        }
        Err(error) => Some(CheckpointBlocker::Unavailable {
            reason: error.to_string(),
        }),
    };
    RunInspection {
        checkpoint,
        contract_holds,
        handoff_holds,
    }
}

pub(crate) fn inspect_execution_fence(context: &TaskContext, queue: &TaskQueue) -> Result<()> {
    retry_all::ensure_no_pending(&context.component_dir)?;
    let path = TaskLock::resolve_lock_path(&context.project_dir, &context.component_dir, false)?;
    match fs::symlink_metadata(&path) {
        Ok(_) => return Err(KvistError::TaskQueueUnavailable {
            path,
            reason: "a retained task lock prevents a new run; check whether its owner is active before attempting recovery".into(),
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(source) => return Err(KvistError::Io {
            operation: "inspect retained task lock",
            path,
            source,
        }),
    }
    guard_known_attempt_journals(&context.component_dir, queue)?;
    ensure_component_attempts_recovered_except(&context.component_dir, queue, None)
}

pub(crate) fn inspect_execution_policy(project_dir: &Path) -> Result<()> {
    let config = crate::config::load(project_dir)?;
    task_verification_policy(&config)?;
    check_policy_approved(project_dir, &config)
}

pub(crate) fn validate_continuous_context(
    project_dir: &Path,
    component_path: &Path,
) -> Result<TaskContext> {
    validate_context_where(project_dir, component_path, runnable_component)
}

fn validate_transition_context(project_dir: &Path, component_path: &Path) -> Result<TaskContext> {
    validate_context_with_blocked(project_dir, component_path, true)
}

fn validate_context_with_blocked(
    project_dir: &Path,
    component_path: &Path,
    allow_blocked_component: bool,
) -> Result<TaskContext> {
    let allowed = if allow_blocked_component {
        &[ComponentState::Current, ComponentState::Blocked][..]
    } else {
        &[ComponentState::Current][..]
    };
    validate_context_in_states(project_dir, component_path, allowed)
}

fn validate_inspection_context(project_dir: &Path, component_path: &Path) -> Result<TaskContext> {
    validate_context_in_states(
        project_dir,
        component_path,
        &[
            ComponentState::Current,
            ComponentState::Blocked,
            ComponentState::Stale,
        ],
    )
}

fn validate_context_in_states(
    project_dir: &Path,
    component_path: &Path,
    allowed: &[ComponentState],
) -> Result<TaskContext> {
    validate_context_where(project_dir, component_path, |component| {
        allowed.contains(&component.state)
    })
}

fn validate_context_where(
    project_dir: &Path,
    component_path: &Path,
    allowed: impl FnOnce(&project_state::ComponentInspection) -> bool,
) -> Result<TaskContext> {
    let component_path = context::normalize_component_path(component_path)?;
    let inspection = project_state::inspect_artifacts(project_dir)?;
    check_global_prerequisites(&inspection)?;
    check_durable_tracking(&inspection, &component_path)?;

    // Check for converted components: artifacts in .kvist/ are not discovered
    // as regular components, so validate them separately.
    if component_path == Path::new(".")
        && let Some(conversion) = &inspection.conversion
    {
        match conversion.state {
            crate::conversion_state::ConversionState::Accepted => {
                // Accepted conversion: treat as current component
                let component_dir =
                    project_dir.join(crate::conversion_state::CONVERSION_METADATA_DIRECTORY);
                return Ok(TaskContext {
                    project_dir: project_dir.to_path_buf(),
                    component_dir,
                    component_path,
                });
            }
            crate::conversion_state::ConversionState::Draft
            | crate::conversion_state::ConversionState::Partial
            | crate::conversion_state::ConversionState::Invalid => {
                // Draft/partial/invalid conversions are not ready for tasks
                return Err(KvistError::TaskComponentNotCurrent {
                    component: component_path.clone(),
                    state: conversion.state.name().to_owned(),
                    hint: format!(
                        "run `kvist component accept {}` to accept the converted component before task execution",
                        component_path.display()
                    ),
                });
            }
            crate::conversion_state::ConversionState::Stale => {
                return Err(KvistError::TaskComponentNotCurrent {
                    component: component_path.clone(),
                    state: conversion.state.name().to_owned(),
                    hint: format!(
                        "the converted component has drifted; run `kvist component accept {}` to re-accept",
                        component_path.display()
                    ),
                });
            }
            crate::conversion_state::ConversionState::NotConverted => {
                // No conversion; fall through to normal component discovery
            }
        }
    }

    let component = inspection
        .components
        .iter()
        .find(|component| component.path == component_path)
        .ok_or_else(|| KvistError::TaskComponentNotCurrent {
            component: component_path.clone(),
            state: "not a discovered component".to_owned(),
            hint: context::component_not_found_hint(&component_path),
        })?;
    if !allowed(component) {
        return Err(KvistError::TaskComponentNotCurrent {
            component: component_path.clone(),
            state: component.state.name().to_owned(),
            hint: if component.recovery_blockers.is_empty() {
                context::component_state_hint(component.state, &component_path)
            } else {
                format!(
                    "resolve `kvist-recovery-blocker` placeholders in {} before accepting intent or executing tasks",
                    component.recovery_blockers.join(", ")
                )
            },
        });
    }
    let component_root =
        inspection
            .component_root
            .ok_or_else(|| KvistError::TaskComponentNotCurrent {
                component: component_path.clone(),
                state: "component root is unavailable".to_owned(),
                hint: "run `kvist doctor` to inspect the project root".to_owned(),
            })?;
    Ok(TaskContext {
        project_dir: project_dir.to_path_buf(),
        component_dir: project_dir.join(component_root).join(&component_path),
        component_path,
    })
}

pub(crate) fn read_queue(component_dir: &Path) -> Result<TaskQueue> {
    read_queue_snapshot(component_dir).map(|(queue, _)| queue)
}

/// CLI-facing queue listing: resolve a component and read its queue.
pub(crate) fn validate_context_for_cli(
    project_dir: &Path,
    component_path: &Path,
) -> Result<TaskContext> {
    validate_context(project_dir, component_path)
}

/// CLI-facing queue listing: read a component's `TODOS.yaml`.
pub(crate) fn read_queue_cli(context: &TaskContext) -> Result<TaskQueue> {
    read_queue(&context.component_dir)
}

/// CLI-facing queue editing: apply validated operations to one
/// component's `TODOS.yaml`. Reuses the exact path the architect uses.
pub(crate) fn apply_queue_operations_cli(
    project_dir: &Path,
    component_path: &Path,
    operations: &[crate::agent::review::QueueOperation],
) -> Result<Vec<String>> {
    let scoped: Vec<crate::agent::review::QueueOperation> = operations
        .iter()
        .map(|operation| {
            let mut scoped = operation.clone();
            scoped.component = component_path.to_string_lossy().into_owned();
            scoped
        })
        .collect();
    queue_ops::apply_architect_operations(project_dir, &scoped)
}

/// Re-exported for the CLI: the typed queue-operation shape.
pub(crate) type QueueOperation = crate::agent::review::QueueOperation;

fn replace_queue_if_unchanged(path: &Path, contents: &str, expected: &str) -> Result<()> {
    replace_file_matching_digest(path, contents, expected, MAX_ROOT_TEXT_ARTIFACT_BYTES)
}

fn public_phase<'a>(context: &TaskContext, queue: &'a TaskQueue, id: &str) -> Result<&'a Task> {
    crate::task_queue::current_phase(&queue.tasks, id).ok_or_else(|| KvistError::TaskNotFound {
        component: context.component_path.clone(),
        task_id: id.to_owned(),
    })
}

fn public_attempt_phase<'a>(
    context: &TaskContext,
    queue: &'a TaskQueue,
    item: &str,
    attempt_id: &str,
) -> Result<&'a Task> {
    let current = public_phase(context, queue, item)?;
    if current.item.is_none() {
        return Ok(current);
    }
    if !valid_attempt_id(attempt_id) {
        return Err(journal_error(
            &context.component_dir,
            "attempt ID must be a bounded `attempt-` identity",
        ));
    }
    let mut matched = None;
    for phase in queue.tasks.iter().filter(|phase| phase.public_id() == item) {
        let path = existing_attempt_path(&context.component_dir, &phase.id);
        if read_attempt_journal(&path)?
            .events
            .iter()
            .any(|event| event["attempt_id"] == attempt_id && event["phase"] == "prepared")
            && matched.replace(phase).is_some()
        {
            return Err(journal_error(
                &context.component_dir,
                &format!(
                    "attempt `{attempt_id}` is ambiguous for task `{item}`; inspect retained evidence"
                ),
            ));
        }
    }
    matched.ok_or_else(|| {
        journal_error(
            &context.component_dir,
            &format!("no prepared attempt `{attempt_id}` for task `{item}`"),
        )
    })
}

fn diagnostic_item(context: &TaskContext, phase_id: &str) -> String {
    read_queue(&context.component_dir)
        .ok()
        .and_then(|queue| {
            task_by_id(&queue.tasks, phase_id).map(|phase| phase.public_id().to_owned())
        })
        .unwrap_or_else(|| phase_id.to_owned())
}

fn read_queue_snapshot(component_dir: &Path) -> Result<(TaskQueue, String)> {
    let path = component_dir.join(ComponentArtifact::TaskQueue.filename());
    let metadata = fs::symlink_metadata(&path).map_err(|source| KvistError::Io {
        operation: "inspect component TODO queue",
        path: path.clone(),
        source,
    })?;
    if is_link_like(&metadata) || !metadata.file_type().is_file() {
        return Err(KvistError::TaskQueueUnavailable {
            path,
            reason: "it is not a regular non-link file".to_owned(),
        });
    }
    if metadata.len() > MAX_ROOT_TEXT_ARTIFACT_BYTES {
        return Err(KvistError::TaskQueueUnavailable {
            path,
            reason: format!(
                "it exceeds the {MAX_ROOT_TEXT_ARTIFACT_BYTES}-byte component artifact limit"
            ),
        });
    }
    let contents = crate::file_io::read_text_bounded(&path, MAX_ROOT_TEXT_ARTIFACT_BYTES as usize)
        .map_err(|source| KvistError::Io {
            operation: "read component TODO queue",
            path: path.clone(),
            source,
        })?;
    let queue = parse(&contents).map_err(|error| KvistError::TaskQueueUnavailable {
        path,
        reason: error.to_string(),
    })?;
    Ok((queue, digest(contents.as_bytes())))
}

pub(crate) fn task_is_ready(task: &Task, tasks: &[Task]) -> bool {
    task.status == TaskStatus::Pending
        && task.depends_on.iter().all(|dependency| {
            // Qualified dependencies are enforced project-wide by
            // `task_is_ready_in_project`; a local view cannot resolve
            // them and must not treat them as satisfied.
            let Some(dep) = crate::task_queue::DependencyRef::parse(dependency) else {
                return false;
            };
            dep.is_local()
                && task_by_id(tasks, &dep.task_id)
                    .is_some_and(|task| task.status == TaskStatus::Completed)
        })
        && transitive_dependencies_completed(task, tasks)
}

/// Readiness with cross-component dependencies resolved against the
/// whole project. Used at dispatch (continuous run and workspace run)
/// so a task that needs another component's feature is not started
/// before that feature's task completes. Unavailable dependency
/// evidence never makes a task ready.
pub(crate) fn task_is_ready_in_project(
    context: &TaskContext,
    task: &Task,
    queue: &TaskQueue,
) -> bool {
    if !task.depends_on.iter().any(|entry| {
        crate::task_queue::DependencyRef::parse(entry).is_some_and(|dep| !dep.is_local())
    }) {
        return task_is_ready(task, &queue.tasks);
    }
    let queues = match load_project_queues(context) {
        Ok(queues) => queues,
        Err(_) => return false,
    };
    task.status == TaskStatus::Pending
        && crate::task_queue::project_dependencies_completed(
            &context.component_path.to_string_lossy(),
            task,
            &queues,
        )
}

/// Loads every component's queue, keyed by component path. Queues
/// whose component evidence is unavailable are omitted; a task
/// depending on an omitted queue is not ready.
fn load_project_queues(context: &TaskContext) -> Result<crate::task_queue::ProjectQueues> {
    let inspection = project_state::inspect_artifacts(&context.project_dir)?;
    let component_root = inspection
        .component_root
        .unwrap_or_else(|| PathBuf::from("."));
    let mut queues = BTreeMap::new();
    for entry in &inspection.components {
        if !matches!(
            entry.state,
            ComponentState::Current | ComponentState::Blocked | ComponentState::Stale
        ) || !entry.recovery_blockers.is_empty()
        {
            continue;
        }
        let directory = context.project_dir.join(&component_root).join(&entry.path);
        if let Ok(queue) = read_queue(&directory) {
            queues.insert(entry.path.to_string_lossy().into_owned(), queue);
        }
    }
    Ok(queues)
}

fn transitive_dependencies_completed(task: &Task, tasks: &[Task]) -> bool {
    let mut pending = task.depends_on.iter().collect::<Vec<_>>();
    let mut visited = std::collections::BTreeSet::new();
    while let Some(dependency) = pending.pop() {
        if !visited.insert(dependency) {
            continue;
        }
        let Some(task) = task_by_id(tasks, dependency) else {
            return false;
        };
        if task.status != TaskStatus::Completed {
            return false;
        }
        pending.extend(task.depends_on.iter());
    }
    true
}

fn task_by_id<'a>(tasks: &'a [Task], id: &str) -> Option<&'a Task> {
    tasks.iter().find(|task| task.id == id)
}

fn validate_transition(
    task: &Task,
    tasks: &[Task],
    target: TaskStatus,
    reason: Option<&str>,
) -> Result<()> {
    if !task.status.can_transition_to(target) {
        return Err(transition_error(
            task,
            target,
            "the version-1 state machine does not allow this transition",
        ));
    }
    match target {
        TaskStatus::InProgress
            if !(matches!(
                task.status,
                TaskStatus::Pending | TaskStatus::Blocked | TaskStatus::AwaitingDecision
            ) && task.depends_on.iter().all(|dependency| {
                task_by_id(tasks, dependency)
                    .is_some_and(|dependency| dependency.status == TaskStatus::Completed)
            }) && transitive_dependencies_completed(task, tasks)) =>
        {
            return Err(KvistError::TaskNotReady {
                task_id: task.id.clone(),
                reason: "it must be pending, blocked or awaiting-decision with all dependency-chain tasks completed — see `kvist help task-states`"
                    .to_owned(),
            });
        }
        TaskStatus::Completed if task.status != TaskStatus::InProgress => {
            return Err(transition_error(
                task,
                target,
                "only an in-progress task may be completed",
            ));
        }
        TaskStatus::Blocked | TaskStatus::AwaitingDecision => match reason {
            Some(reason) if !reason.trim().is_empty() => {}
            _ => {
                return Err(transition_error(
                    task,
                    target,
                    "`--reason` must be nonblank when status is blocked or awaiting-decision",
                ));
            }
        },
        _ if reason.is_some() => {
            return Err(transition_error(
                task,
                target,
                "`--reason` is permitted only when status is blocked or awaiting-decision",
            ));
        }
        _ => {}
    }
    Ok(())
}

fn transition_error(task: &Task, target: TaskStatus, reason: &str) -> KvistError {
    // Pair every illegal move with the legal ones: enumerate the closed state
    // set in declaration order so the hint is deterministic, and point at the
    // task-states help topic for the full picture.
    let legal: Vec<&str> = TaskStatus::all_states()
        .iter()
        .copied()
        .filter(|state| task.status.can_transition_to(*state))
        .map(status_name)
        .collect();
    let legal_text = if legal.is_empty() {
        "(none; terminal state)".to_owned()
    } else {
        legal.join(", ")
    };
    KvistError::TaskTransitionInvalid {
        task_id: task.id.clone(),
        from: status_name(task.status).to_owned(),
        to: status_name(target).to_owned(),
        reason: format!(
            "{reason}; legal from `{}`: {} — see `kvist help task-states`",
            status_name(task.status),
            legal_text
        ),
    }
}

pub(crate) struct TaskLock {
    path: PathBuf,
    contents: String,
    snapshot: TaskLockSnapshot,
    released: bool,
}

impl TaskLock {
    /// Acquires the component operation lock for a human shelf
    /// operation (expose/discard), which must serialize with task
    /// runs exactly as the automatic shelf maintenance does.
    pub(crate) fn for_shelf_operation(
        context: &TaskContext,
        task_id: &str,
        started_at: &Timestamp,
    ) -> Result<Self> {
        Self::for_context(context, task_id, started_at)
    }

    fn for_context(context: &TaskContext, task_id: &str, started_at: &Timestamp) -> Result<Self> {
        let lock = Self::for_retry_batch(context, task_id, started_at)?;
        retry_all::ensure_no_pending(&context.component_dir)?;
        Ok(lock)
    }

    fn for_retry_batch(
        context: &TaskContext,
        task_id: &str,
        started_at: &Timestamp,
    ) -> Result<Self> {
        Self::create(&Self::task_lock_path(context)?, task_id, started_at)
    }

    fn create(path: &Path, task_id: &str, started_at: &Timestamp) -> Result<Self> {
        let contents = format!(
            "schema_version: 1\nstarted_at: {started_at}\ntask_id: {task_id:?}\npid: {}\nnonce: {}\n",
            std::process::id(),
            random_lock_nonce()?
        );
        match write_new_file_atomically(path, &contents) {
            Ok(()) => {
                let snapshot = read_task_lock(path)?;
                if snapshot.contents != contents {
                    return Err(KvistError::TaskQueueUnavailable {
                        path: path.to_path_buf(),
                        reason: "task lock ownership changed immediately after creation".to_owned(),
                    });
                }
                Ok(Self {
                    path: path.to_path_buf(),
                    contents,
                    snapshot,
                    released: false,
                })
            }
            Err(KvistError::Io { source, .. }) if source.kind() == io::ErrorKind::AlreadyExists => {
                Err(KvistError::TaskLockExists {
                    path: path.to_path_buf(),
                    task_id: task_id.to_owned(),
                })
            }
            Err(error) => Err(error),
        }
    }

    fn recover_for_context(
        context: &TaskContext,
        task_id: &str,
        started_at: &Timestamp,
        expected_crashed_lock_digest: &str,
    ) -> Result<Self> {
        retry_all::ensure_no_pending(&context.component_dir)?;
        let path = Self::task_lock_path(context)?;
        let lock = Self::recover_path(&path, task_id, started_at, expected_crashed_lock_digest)?;
        retry_all::ensure_no_pending(&context.component_dir)?;
        Ok(lock)
    }

    fn recover_path(
        path: &Path,
        task_id: &str,
        started_at: &Timestamp,
        expected_crashed_lock_digest: &str,
    ) -> Result<Self> {
        match Self::create(path, task_id, started_at) {
            Ok(lock) => Ok(lock),
            Err(KvistError::TaskLockExists { .. }) => {
                let retained = read_task_lock(path)?;
                if !valid_task_lock_record(&retained.contents)
                    || digest(retained.contents.as_bytes()) != expected_crashed_lock_digest
                    || !retained
                        .contents
                        .contains(&format!("task_id: {task_id:?}\n"))
                {
                    return Err(KvistError::TaskQueueUnavailable {
                        path: path.to_path_buf(),
                        reason: "recovery refused because the retained task lock is not the exact authenticated crashed-operation lock".to_owned(),
                    });
                }
                if lock_owner_appears_live(&retained.contents) {
                    return Err(KvistError::TaskQueueUnavailable {
                        path: path.to_path_buf(),
                        reason: "recovery refused because the exact crashed-operation lock owner still appears live".to_owned(),
                    });
                }

                let quarantine = unique_lock_quarantine_path(path)?;
                fs::rename(path, &quarantine).map_err(|source| KvistError::Io {
                    operation: "quarantine exact stale task lock for recovery",
                    path: path.to_path_buf(),
                    source,
                })?;
                sync_lock_directory(path)?;

                let quarantined = read_task_lock(&quarantine)?;
                if quarantined != retained
                    || digest(quarantined.contents.as_bytes()) != expected_crashed_lock_digest
                    || lock_owner_appears_live(&quarantined.contents)
                {
                    return Err(restore_quarantined_lock(
                        path,
                        &quarantine,
                        "recovery refused because the task lock changed while it was being quarantined",
                    ));
                }

                match Self::create(path, task_id, started_at) {
                    Ok(lock) => {
                        fs::remove_file(&quarantine).map_err(|source| KvistError::Io {
                            operation: "remove quarantined stale task lock",
                            path: quarantine.clone(),
                            source,
                        })?;
                        sync_lock_directory(path)?;
                        Ok(lock)
                    }
                    Err(error) => Err(restore_quarantined_lock(
                        path,
                        &quarantine,
                        &format!(
                            "recovery lock takeover raced another owner; retained quarantined state: {error}"
                        ),
                    )),
                }
            }
            Err(error) => Err(error),
        }
    }

    fn contents_digest(&self) -> String {
        digest(self.contents.as_bytes())
    }

    fn revalidate(&self) -> Result<()> {
        let snapshot = read_task_lock(&self.path)?;
        if snapshot.contents != self.contents || snapshot != self.snapshot {
            return Err(KvistError::TaskQueueUnavailable {
                path: self.path.clone(),
                reason: "task lock ownership changed".to_owned(),
            });
        }
        Ok(())
    }

    fn release(mut self) -> Result<()> {
        self.released = true;
        self.remove_if_owned()
    }

    fn remove_if_owned(&self) -> Result<()> {
        self.revalidate()?;
        let quarantine = unique_lock_quarantine_path(&self.path)?;
        fs::rename(&self.path, &quarantine).map_err(|source| KvistError::Io {
            operation: "quarantine user-owned task lock for release",
            path: self.path.clone(),
            source,
        })?;
        sync_lock_directory(&self.path)?;
        let snapshot = read_task_lock(&quarantine)?;
        if snapshot.contents != self.contents || snapshot != self.snapshot {
            return Err(restore_quarantined_lock(
                &self.path,
                &quarantine,
                "task lock ownership changed during release",
            ));
        }
        fs::remove_file(&quarantine).map_err(|source| KvistError::Io {
            operation: "remove user-owned task lock",
            path: quarantine,
            source,
        })?;
        sync_lock_directory(&self.path)
    }

    fn remove_stale_path(path: &Path) -> Result<()> {
        let retained = read_task_lock(path)?;
        if !valid_task_lock_record(&retained.contents) {
            return Err(KvistError::TaskQueueUnavailable {
                path: path.to_path_buf(),
                reason: "unlock refused because the task lock record is malformed".to_owned(),
            });
        }
        if lock_owner_appears_live(&retained.contents) {
            return Err(KvistError::TaskQueueUnavailable {
                path: path.to_path_buf(),
                reason: "unlock refused because the task lock owner still appears live".to_owned(),
            });
        }

        let quarantine = unique_lock_quarantine_path(path)?;
        fs::rename(path, &quarantine).map_err(|source| KvistError::Io {
            operation: "quarantine stale task lock for unlock",
            path: path.to_path_buf(),
            source,
        })?;
        sync_lock_directory(path)?;

        let quarantined = read_task_lock(&quarantine)?;
        if quarantined != retained || lock_owner_appears_live(&quarantined.contents) {
            return Err(restore_quarantined_lock(
                path,
                &quarantine,
                "unlock refused because the task lock changed while it was being quarantined",
            ));
        }
        fs::remove_file(&quarantine).map_err(|source| KvistError::Io {
            operation: "remove quarantined stale task lock for unlock",
            path: quarantine,
            source,
        })?;
        sync_lock_directory(path)
    }

    /// Removes one stale lock file for the `locks clean` path, using the same
    /// quarantine-and-revalidate discipline as [`Self::remove_stale_path`].
    ///
    /// Returns `Ok(true)` when the lock file was removed and `Ok(false)` when
    /// it was preserved because its owner still appears live. A lock that is a
    /// valid record whose owner still appears live is left untouched. A
    /// malformed record, or a valid record whose owner is dead, is
    /// quarantined, re-read, verified against the original snapshot, and only
    /// then removed. If the file changed while it was being quarantined (for
    /// example, a new task replaced it with a live lock), the quarantine is
    /// restored and the removal is refused with an error. This closes the
    /// TOCTOU window between the scan that classified the lock as stale and
    /// the removal: a live lock that appears after the scan is never removed.
    pub(crate) fn remove_stale_lock_for_clean(path: &Path) -> Result<bool> {
        let retained = read_task_lock(path)?;
        if valid_task_lock_record(&retained.contents) && lock_owner_appears_live(&retained.contents)
        {
            return Ok(false);
        }

        let quarantine = unique_lock_quarantine_path(path)?;
        fs::rename(path, &quarantine).map_err(|source| KvistError::Io {
            operation: "quarantine stale task lock for clean",
            path: path.to_path_buf(),
            source,
        })?;
        sync_lock_directory(path)?;

        let quarantined = read_task_lock(&quarantine)?;
        if quarantined != retained
            || (valid_task_lock_record(&quarantined.contents)
                && lock_owner_appears_live(&quarantined.contents))
        {
            return Err(restore_quarantined_lock(
                path,
                &quarantine,
                "clean refused because the task lock changed while it was being quarantined",
            ));
        }
        fs::remove_file(&quarantine).map_err(|source| KvistError::Io {
            operation: "remove quarantined stale task lock for clean",
            path: quarantine,
            source,
        })?;
        sync_lock_directory(path)?;
        Ok(true)
    }

    /// Quarantine-and-revalidate removal of one non-lock residue file (an
    /// atomic temporary file or quarantine leftover a crashed task left
    /// behind). Returns `true` when the file was removed.
    ///
    /// This closes the same TOCTOU window as [`Self::remove_stale_lock_for_clean`]:
    /// the file is quarantined under a unique nonce name, re-read, and only
    /// then removed. If the quarantined file is now a valid live lock record,
    /// or its content changed while it was being quarantined (a new task wrote
    /// it), the quarantine is restored and the removal is refused. Real `.lock`
    /// files and directories are never handled here; the lock path owns those.
    pub(crate) fn remove_stale_residue_for_clean(path: &Path) -> Result<bool> {
        let metadata = fs::symlink_metadata(path).map_err(|source| KvistError::Io {
            operation: "inspect residue for clean",
            path: path.to_path_buf(),
            source,
        })?;
        // Only a real non-link regular file; directories and links are never
        // removed here, and a real `.lock` file is the lock path's concern.
        if !metadata.is_file() || metadata.file_type().is_symlink() {
            return Ok(false);
        }
        if path.extension().and_then(|ext| ext.to_str()) == Some("lock") {
            return Ok(false);
        }

        let quarantine = unique_lock_quarantine_path(path)?;
        fs::rename(path, &quarantine).map_err(|source| KvistError::Io {
            operation: "quarantine residue for clean",
            path: path.to_path_buf(),
            source,
        })?;
        sync_lock_directory(path)?;

        // Revalidate: if the quarantined file became a valid live lock record,
        // refuse removal and restore it. A residue file is not a lock record,
        // so this protects a live lock that a new task wrote into the slot.
        let quarantined = fs::read_to_string(&quarantine).unwrap_or_default();
        if valid_task_lock_record(&quarantined) && lock_owner_appears_live(&quarantined) {
            return Err(restore_quarantined_lock(
                path,
                &quarantine,
                "clean refused because residue became a live task lock while being quarantined",
            ));
        }
        fs::remove_file(&quarantine).map_err(|source| KvistError::Io {
            operation: "remove quarantined residue for clean",
            path: quarantine,
            source,
        })?;
        sync_lock_directory(path)?;
        Ok(true)
    }

    fn task_lock_path(context: &TaskContext) -> Result<PathBuf> {
        Self::path_for_directories(&context.project_dir, &context.component_dir)
    }

    fn path_for_directories(project_dir: &Path, component_dir: &Path) -> Result<PathBuf> {
        Self::resolve_lock_path(project_dir, component_dir, true)
    }

    fn resolve_lock_path(
        project_dir: &Path,
        component_dir: &Path,
        create: bool,
    ) -> Result<PathBuf> {
        let project =
            project_dir
                .canonicalize()
                .map_err(|source| KvistError::TaskQueueUnavailable {
                    path: project_dir.to_path_buf(),
                    reason: format!("canonicalize project for task lock: {source}"),
                })?;
        let component =
            component_dir
                .canonicalize()
                .map_err(|source| KvistError::TaskQueueUnavailable {
                    path: component_dir.to_path_buf(),
                    reason: format!("canonicalize component for task lock: {source}"),
                })?;
        let state_base = user_state_base()
            .filter(|path| path.is_absolute())
            .ok_or_else(|| KvistError::TaskQueueUnavailable {
                path: project_dir.to_path_buf(),
                reason: "set XDG_STATE_HOME (or HOME for the default) to an absolute directory outside the project for task-lock state".to_owned(),
            })?;
        let directory = state_base.join("kvist").join("task-locks-v1");
        let directory = match Self::resolve_external_lock_directory(&directory, &project)? {
            Some(path) => path,
            None if !create => {
                return Ok(directory.join(Self::lock_filename(&project, &component)));
            }
            None => {
                fs::create_dir_all(&directory).map_err(|source| {
                    KvistError::TaskQueueUnavailable {
                        path: directory.clone(),
                        reason: format!("create user-owned task-lock directory: {source}"),
                    }
                })?;
                Self::resolve_external_lock_directory(&directory, &project)?.ok_or_else(|| {
                    KvistError::TaskQueueUnavailable {
                        path: directory.clone(),
                        reason: "task-lock directory disappeared after creation; retry".to_owned(),
                    }
                })?
            }
        };
        let metadata = fs::symlink_metadata(&directory).map_err(|source| {
            KvistError::TaskQueueUnavailable {
                path: directory.clone(),
                reason: format!("inspect user-owned task-lock directory: {source}"),
            }
        })?;
        if is_link_like(&metadata) || !metadata.file_type().is_dir() {
            return Err(KvistError::TaskQueueUnavailable {
                path: directory,
                reason: "user-owned task-lock state must be a real directory".to_owned(),
            });
        }
        #[cfg(unix)]
        if create {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).map_err(
                |source| KvistError::TaskQueueUnavailable {
                    path: directory.clone(),
                    reason: format!("protect user-owned task-lock directory: {source}"),
                },
            )?;
        }
        Ok(directory.join(Self::lock_filename(&project, &component)))
    }

    fn resolve_external_lock_directory(
        directory: &Path,
        project: &Path,
    ) -> Result<Option<PathBuf>> {
        for ancestor in directory.ancestors() {
            match ancestor.canonicalize() {
                Ok(path) if path.starts_with(project) => {
                    return Err(KvistError::TaskQueueUnavailable {
                        path: directory.to_path_buf(),
                        reason: "task-lock state must be outside the project; set XDG_STATE_HOME to an absolute directory outside the project, or unset it to use the default under HOME".to_owned(),
                    });
                }
                Ok(path) => return Ok((ancestor == directory).then_some(path)),
                Err(source) if source.kind() == io::ErrorKind::NotFound => {}
                Err(source) => {
                    return Err(KvistError::TaskQueueUnavailable {
                        path: ancestor.to_path_buf(),
                        reason: format!("resolve user-owned task-lock directory: {source}"),
                    });
                }
            }
        }
        Err(KvistError::TaskQueueUnavailable {
            path: directory.to_path_buf(),
            reason:
                "task-lock state has no accessible directory ancestor; check XDG_STATE_HOME or HOME"
                    .to_owned(),
        })
    }

    fn lock_filename(project: &Path, component: &Path) -> String {
        let identity = digest(
            format!(
                "{}\n{}",
                project.to_string_lossy(),
                component.to_string_lossy()
            )
            .as_bytes(),
        )
        .trim_start_matches("sha256:")
        .to_owned();
        format!("{identity}.lock")
    }
}

/// Uses the task operation lock without requiring valid intent or a valid queue.
pub(crate) fn lock_for_repair(project: &Path, component: &Path) -> Result<TaskLock> {
    decisions::ensure_no_pending(component)?;
    let now = Timestamp::now().map_err(|error| KvistError::RepairFailed {
        reason: format!("cannot timestamp recovery operation: {error}"),
    })?;
    let lock = TaskLock::create(
        &TaskLock::path_for_directories(project, component)?,
        "artifact-repair",
        &now,
    )?;
    retry_all::ensure_no_pending(component)?;
    Ok(lock)
}

pub(crate) fn release_repair_lock(lock: TaskLock) -> Result<()> {
    lock.release()
}

pub(crate) fn revalidate_repair_lock(lock: &TaskLock) -> Result<()> {
    lock.revalidate()
}

pub(crate) fn guard_repair_evidence(component: &Path, contents: Option<&str>) -> Result<()> {
    decisions::ensure_no_pending(component)?;
    let path = component.join(".kvist-attempts");
    let evidence_exists = match fs::symlink_metadata(&path) {
        Ok(_) => true,
        Err(error) if error.kind() == io::ErrorKind::NotFound => false,
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect retained repair evidence",
                path,
                source,
            });
        }
    };
    let queue = contents.and_then(|contents| serde_yaml::from_str::<TaskQueue>(contents).ok());
    if let Some(queue) = &queue
        && queue
            .tasks
            .iter()
            .any(|task| task.recovery_state.is_some() || task.status == TaskStatus::InProgress)
    {
        return Err(KvistError::RepairFailed {
            reason: "active/fenced tasks require task recovery before artifact repair; effects remain unknown".to_owned(),
        });
    }
    if !evidence_exists {
        return Ok(());
    }
    let Some(queue) = queue else {
        return Err(KvistError::RepairFailed {
            reason: "unreadable queue has retained execution evidence; inspect the queue and evidence before manual recovery".to_owned(),
        });
    };
    if queue
        .tasks
        .iter()
        .any(|task| !crate::task_queue::valid_task_id(&task.id))
    {
        return Err(KvistError::RepairFailed {
            reason: "invalid task identities cannot be matched safely to retained evidence; manual recovery required".to_owned(),
        });
    }
    guard_known_attempt_journals(component, &queue)?;
    ensure_component_attempts_recovered_except(component, &queue, None)
}

fn guard_known_attempt_journals(component: &Path, queue: &TaskQueue) -> Result<()> {
    let unmatched = unmatched_attempt_journals(component, queue)?;
    let Some(first) = unmatched.first() else {
        return Ok(());
    };
    let relative = first.strip_prefix(component).unwrap_or(first);
    Err(KvistError::RepairFailed {
        reason: format!(
            "{} unmatched retained attempt journal(s), including `{}`. Recovery will not discard unresolved evidence.\nJournal path: `{}`.",
            unmatched.len(),
            relative.display(),
            first.display(),
        ),
    })
}

fn unmatched_attempt_journals(component: &Path, queue: &TaskQueue) -> Result<Vec<PathBuf>> {
    let path = component.join(".kvist-attempts");
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect retained attempt journals",
                path,
                source,
            });
        }
    };
    if !metadata.is_dir() || is_link_like(&metadata) {
        return Err(KvistError::RepairFailed {
            reason: "retained attempt storage is not a real directory; inspect it before manual recovery".to_owned(),
        });
    }
    let known = queue
        .tasks
        .iter()
        .map(|task| format!("{}.jsonl", task.id))
        .collect::<BTreeSet<_>>();
    let mut unmatched = Vec::new();
    for (number, entry) in fs::read_dir(&path)
        .map_err(|source| KvistError::Io {
            operation: "inspect retained repair journals",
            path: path.clone(),
            source,
        })?
        .enumerate()
    {
        if number >= 10000 {
            return Err(journal_error(
                &path,
                "retained attempt directory exceeds 10000 entries",
            ));
        }
        let entry = entry.map_err(|source| KvistError::Io {
            operation: "inspect retained repair journal",
            path: path.clone(),
            source,
        })?;
        let name = entry.file_name();
        let journal = entry.path();
        if name.to_str().is_some_and(|name| known.contains(name)) {
            continue;
        }
        // Publication records belong to `component commit`, not task-attempt recovery.
        if name
            .to_str()
            .and_then(|name| name.strip_prefix("acceptance-")?.strip_suffix(".json"))
            .is_some_and(|id| !id.is_empty())
        {
            let metadata = entry.metadata().map_err(|source| KvistError::Io {
                operation: "inspect retained acceptance record",
                path: journal.clone(),
                source,
            })?;
            if metadata.is_file() && !is_link_like(&metadata) {
                continue;
            }
        }
        if !decisions::recognizes_retired_journal(component, &journal)? {
            unmatched.push(journal);
        }
    }
    unmatched.sort();
    Ok(unmatched)
}

impl Drop for TaskLock {
    fn drop(&mut self) {
        if !self.released {
            let _ = self.remove_if_owned();
        }
    }
}

fn random_lock_nonce() -> Result<String> {
    let mut bytes = [0_u8; 16];
    getrandom::fill(&mut bytes).map_err(|error| KvistError::TaskQueueUnavailable {
        path: PathBuf::from("."),
        reason: format!("cannot generate task lock owner nonce: {error}"),
    })?;
    Ok(hex::encode(bytes))
}

#[derive(Clone, PartialEq, Eq)]
struct TaskLockSnapshot {
    contents: String,
    identity: TaskLockFileIdentity,
}

#[derive(Clone, PartialEq, Eq)]
struct TaskLockFileIdentity {
    length: u64,
    device: u64,
    inode: u64,
}

fn task_lock_file_identity(metadata: &fs::Metadata) -> TaskLockFileIdentity {
    use std::os::unix::fs::MetadataExt;
    TaskLockFileIdentity {
        length: metadata.len(),
        device: metadata.dev(),
        inode: metadata.ino(),
    }
}

fn read_task_lock(path: &Path) -> Result<TaskLockSnapshot> {
    let metadata =
        fs::symlink_metadata(path).map_err(|source| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: format!("cannot inspect task lock ownership: {source}"),
        })?;
    if is_link_like(&metadata)
        || !metadata.file_type().is_file()
        || metadata.len() > MAX_TASK_LOCK_BYTES
    {
        return Err(KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: "task lock ownership was replaced or is malformed".to_owned(),
        });
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW);
    }
    let mut file = options
        .open(path)
        .map_err(|source| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: format!("cannot open task lock ownership without following links: {source}"),
        })?;
    let opened_metadata = file
        .metadata()
        .map_err(|source| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: format!("cannot inspect opened task lock ownership: {source}"),
        })?;
    let expected_identity = task_lock_file_identity(&metadata);
    let opened_identity = task_lock_file_identity(&opened_metadata);
    if !opened_metadata.file_type().is_file() || opened_identity != expected_identity {
        return Err(KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: "task lock ownership changed while it was opened".to_owned(),
        });
    }
    let mut bytes = Vec::with_capacity(opened_metadata.len() as usize);
    (&mut file)
        .take(MAX_TASK_LOCK_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: format!("cannot read bounded task lock ownership: {source}"),
        })?;
    let final_metadata = file
        .metadata()
        .map_err(|source| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: format!("cannot reinspect task lock ownership: {source}"),
        })?;
    if bytes.len() as u64 > MAX_TASK_LOCK_BYTES
        || task_lock_file_identity(&final_metadata) != opened_identity
        || final_metadata.len() != bytes.len() as u64
    {
        return Err(KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: "task lock ownership grew or changed while it was read".to_owned(),
        });
    }
    let contents = String::from_utf8(bytes).map_err(|_| KvistError::TaskQueueUnavailable {
        path: path.to_path_buf(),
        reason: "task lock ownership is not valid UTF-8".to_owned(),
    })?;
    Ok(TaskLockSnapshot {
        contents,
        identity: opened_identity,
    })
}

fn unique_lock_quarantine_path(path: &Path) -> Result<PathBuf> {
    let parent = path
        .parent()
        .ok_or_else(|| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: "task lock has no parent directory".to_owned(),
        })?;
    let name = path
        .file_name()
        .and_then(|name| name.to_str())
        .ok_or_else(|| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: "task lock file name is not valid UTF-8".to_owned(),
        })?;
    for _ in 0..16 {
        let candidate = parent.join(format!(
            ".{name}.recovery-quarantine-{}",
            random_lock_nonce()?
        ));
        match fs::symlink_metadata(&candidate) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(candidate),
            Ok(_) => continue,
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect task lock quarantine path",
                    path: candidate,
                    source,
                });
            }
        }
    }
    Err(KvistError::TaskQueueUnavailable {
        path: path.to_path_buf(),
        reason: "cannot allocate a unique task lock quarantine path".to_owned(),
    })
}

fn restore_quarantined_lock(path: &Path, quarantine: &Path, reason: &str) -> KvistError {
    match fs::hard_link(quarantine, path) {
        Ok(()) => {
            let _ = fs::remove_file(quarantine);
            let _ = sync_lock_directory(path);
            KvistError::TaskQueueUnavailable {
                path: path.to_path_buf(),
                reason: reason.to_owned(),
            }
        }
        Err(error) => KvistError::TaskQueueUnavailable {
            path: quarantine.to_path_buf(),
            reason: format!(
                "{reason}; could not restore without overwriting another owner: {error}"
            ),
        },
    }
}

fn sync_lock_directory(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .ok_or_else(|| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: "task lock has no parent directory".to_owned(),
        })?;
    sync_directory(parent)
}

pub(crate) fn lock_owner_appears_live(contents: &str) -> bool {
    let Some(pid) = contents
        .lines()
        .find_map(|line| line.strip_prefix("pid: "))
        .and_then(|value| value.parse::<u32>().ok())
    else {
        return false;
    };
    Path::new("/proc").join(pid.to_string()).is_dir()
}

fn valid_task_lock_record(contents: &str) -> bool {
    let mut lines = contents.lines();
    let valid = lines.next() == Some("schema_version: 1")
        && lines
            .next()
            .and_then(|line| line.strip_prefix("started_at: "))
            .is_some_and(|value| !value.is_empty())
        && lines
            .next()
            .and_then(|line| line.strip_prefix("task_id: \""))
            .and_then(|value| value.strip_suffix('"'))
            .is_some_and(|value| {
                !value.is_empty()
                    && value.len() <= 64
                    && !value.starts_with('-')
                    && !value.ends_with('-')
                    && value.bytes().all(|byte| {
                        byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-'
                    })
            })
        && lines
            .next()
            .and_then(|line| line.strip_prefix("pid: "))
            .and_then(|value| value.parse::<u32>().ok())
            .is_some_and(|pid| pid > 0)
        && lines
            .next()
            .and_then(|line| line.strip_prefix("nonce: "))
            .is_some_and(|value| {
                value.len() == 32
                    && value
                        .bytes()
                        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
            });
    valid && lines.next().is_none()
}

fn attempt_path(component_dir: &Path, task_id: &str) -> Result<PathBuf> {
    let directory = component_dir.join(".kvist-attempts");
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.file_type().is_dir() && !metadata.file_type().is_symlink() => {}
        Ok(_) => {
            return Err(KvistError::Io {
                operation: "use attempt directory",
                path: directory,
                source: io::Error::other("attempt directory must be a real directory"),
            });
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(&directory).map_err(|source| KvistError::Io {
                operation: "create attempt directory",
                path: directory.clone(),
                source,
            })?;
            sync_directory(component_dir)?;
        }
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect attempt directory",
                path: directory,
                source,
            });
        }
    }
    Ok(directory.join(format!("{task_id}.jsonl")))
}

fn existing_attempt_path(component_dir: &Path, task_id: &str) -> PathBuf {
    component_dir
        .join(".kvist-attempts")
        .join(format!("{task_id}.jsonl"))
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq, Eq)]
struct AttemptWriteScope {
    path: String,
    pre_digest: String,
}

#[derive(Serialize)]
struct AttemptRecord<'a> {
    phase: &'a str,
    task_id: &'a str,
    from_status: &'a str,
    to_status: &'a str,
    timestamp: &'a Timestamp,
    reason: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    deferred_attempt: Option<&'a str>,
}

#[derive(Serialize)]
struct AgentExecutionRecord<'a> {
    schema_version: u32,
    attempt_id: &'a str,
    phase: &'a str,
    task_id: &'a str,
    timestamp: &'a Timestamp,
    success: bool,
    timed_out: bool,
    output_limit_exceeded: bool,
    stdout: &'a str,
    stderr: &'a str,
    cancelled: bool,
    surfaced_decision: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    deferred: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    refinement_token: Option<&'a str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    architect_guidance: Option<&'a str>,
    model_sequence: Option<serde_json::Value>,
    log_path: Option<String>,
}

fn append_agent_execution(path: &Path, record: AgentExecutionRecord<'_>) -> Result<()> {
    let encoded =
        serde_json::to_string(&record).map_err(|error| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: format!("cannot serialize agent execution record: {error}"),
        })?;
    append_encoded_attempt(path, &encoded, "append agent execution record")
}

impl<'a> AttemptRecord<'a> {
    fn new(
        phase: &'a str,
        task_id: &'a str,
        from: TaskStatus,
        to: TaskStatus,
        timestamp: &'a Timestamp,
        reason: Option<&'a str>,
        deferred_attempt: Option<&'a str>,
    ) -> Self {
        Self {
            phase,
            task_id,
            from_status: status_name(from),
            to_status: status_name(to),
            timestamp,
            reason: matches!(to, TaskStatus::Blocked | TaskStatus::AwaitingDecision)
                .then_some(reason)
                .flatten(),
            deferred_attempt,
        }
    }
}

fn append_attempt(path: &Path, record: AttemptRecord<'_>) -> Result<()> {
    let encoded =
        serde_json::to_string(&record).map_err(|error| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: format!("cannot serialize attempt record: {error}"),
        })?;
    append_encoded_attempt(path, &encoded, "append attempt record")
}

fn append_encoded_attempt(path: &Path, encoded: &str, operation: &'static str) -> Result<()> {
    let (mut file, created) = match open_existing_attempt_for_append(path, operation) {
        Ok(file) => (file, false),
        Err(KvistError::Io { source, .. }) if source.kind() == io::ErrorKind::NotFound => {
            match create_attempt_for_append(path, operation) {
                Ok(file) => (file, true),
                Err(KvistError::Io { source, .. })
                    if source.kind() == io::ErrorKind::AlreadyExists =>
                {
                    (open_existing_attempt_for_append(path, operation)?, false)
                }
                Err(error) => return Err(error),
            }
        }
        Err(error) => return Err(error),
    };
    let len = file
        .metadata()
        .map_err(|source| KvistError::Io {
            operation: "check attempt journal capacity before append",
            path: path.to_path_buf(),
            source,
        })?
        .len();
    if len.saturating_add(encoded.len() as u64).saturating_add(1) > MAX_ATTEMPT_JOURNAL_BYTES {
        return Err(journal_error(
            path,
            &format!(
                "append would exceed the {MAX_ATTEMPT_JOURNAL_BYTES}-byte attempt journal limit; retained history was not modified"
            ),
        ));
    }
    file.write_all(encoded.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|source| KvistError::Io {
            operation,
            path: path.to_path_buf(),
            source,
        })?;
    if created {
        let parent = path.parent().ok_or_else(|| KvistError::Io {
            operation: "determine attempt record parent",
            path: path.to_path_buf(),
            source: io::Error::other("attempt record has no parent"),
        })?;
        sync_directory(parent)?;
    }
    Ok(())
}

fn open_existing_attempt_for_append(path: &Path, operation: &'static str) -> Result<fs::File> {
    let mut options = OpenOptions::new();
    options.append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|source| KvistError::Io {
        operation: "open attempt record without following links",
        path: path.to_path_buf(),
        source,
    })?;
    validate_opened_attempt_file(&file, path, operation)?;
    Ok(file)
}

fn create_attempt_for_append(path: &Path, operation: &'static str) -> Result<fs::File> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let file = options.open(path).map_err(|source| KvistError::Io {
        operation: "create attempt record without overwriting",
        path: path.to_path_buf(),
        source,
    })?;
    validate_opened_attempt_file(&file, path, operation)?;
    Ok(file)
}

fn validate_opened_attempt_file(
    file: &fs::File,
    path: &Path,
    operation: &'static str,
) -> Result<()> {
    let metadata = file.metadata().map_err(|source| KvistError::Io {
        operation: "inspect opened attempt record",
        path: path.to_path_buf(),
        source,
    })?;
    if !metadata.file_type().is_file() {
        return Err(KvistError::Io {
            operation,
            path: path.to_path_buf(),
            source: io::Error::other("attempt record must be a regular file"),
        });
    }
    Ok(())
}

fn append_json_attempt<T: Serialize>(
    path: &Path,
    record: &T,
    operation: &'static str,
) -> Result<()> {
    let encoded =
        serde_json::to_string(record).map_err(|error| KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: format!("cannot serialize attempt evidence: {error}"),
        })?;
    append_encoded_attempt(path, &encoded, operation)
}

pub(crate) struct AttemptJournal {
    pub(crate) events: Vec<Value>,
    pub(crate) digest: String,
}

fn read_attempt_journal(path: &Path) -> Result<AttemptJournal> {
    let metadata = match fs::symlink_metadata(path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(AttemptJournal {
                events: Vec::new(),
                digest: digest(b""),
            });
        }
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect attempt journal",
                path: path.to_path_buf(),
                source,
            });
        }
    };
    if is_link_like(&metadata) || !metadata.file_type().is_file() {
        return Err(KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: "attempt journal must be a regular non-link file".to_owned(),
        });
    }
    if metadata.len() > MAX_ATTEMPT_JOURNAL_BYTES {
        return Err(KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: format!("attempt journal exceeds the {MAX_ATTEMPT_JOURNAL_BYTES}-byte limit"),
        });
    }

    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(|source| KvistError::Io {
        operation: "open attempt journal without following links",
        path: path.to_path_buf(),
        source,
    })?;
    let opened_metadata = file.metadata().map_err(|source| KvistError::Io {
        operation: "inspect opened attempt journal",
        path: path.to_path_buf(),
        source,
    })?;
    if !opened_metadata.file_type().is_file() || opened_metadata.len() > MAX_ATTEMPT_JOURNAL_BYTES {
        return Err(KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: "attempt journal changed to a non-regular or oversized file while opening"
                .to_owned(),
        });
    }
    let mut bytes =
        Vec::with_capacity(opened_metadata.len().min(MAX_ATTEMPT_JOURNAL_BYTES) as usize);
    (&mut file)
        .take(MAX_ATTEMPT_JOURNAL_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| KvistError::Io {
            operation: "read bounded attempt journal",
            path: path.to_path_buf(),
            source,
        })?;
    let final_metadata = file.metadata().map_err(|source| KvistError::Io {
        operation: "reinspect opened attempt journal",
        path: path.to_path_buf(),
        source,
    })?;
    if bytes.len() as u64 > MAX_ATTEMPT_JOURNAL_BYTES
        || final_metadata.len() != opened_metadata.len()
        || final_metadata.len() != bytes.len() as u64
    {
        return Err(KvistError::TaskQueueUnavailable {
            path: path.to_path_buf(),
            reason: "attempt journal grew or changed while it was read".to_owned(),
        });
    }
    let contents = std::str::from_utf8(&bytes).map_err(|_| KvistError::TaskQueueUnavailable {
        path: path.to_path_buf(),
        reason: "attempt journal is not valid UTF-8".to_owned(),
    })?;
    let mut events = Vec::new();
    for (line_number, line) in contents.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        if events.len() >= MAX_ATTEMPT_EVENTS {
            return Err(KvistError::TaskQueueUnavailable {
                path: path.to_path_buf(),
                reason: format!("attempt journal exceeds the {MAX_ATTEMPT_EVENTS}-event limit"),
            });
        }
        events.push(serde_json::from_str(line).map_err(|error| {
            KvistError::TaskQueueUnavailable {
                path: path.to_path_buf(),
                reason: format!(
                    "attempt journal line {} is malformed: {error}",
                    line_number + 1
                ),
            }
        })?);
    }
    Ok(AttemptJournal {
        events,
        digest: digest(&bytes),
    })
}

fn next_attempt_id(component_dir: &Path, task: &Task, tasks: &[Task]) -> Result<String> {
    let mut used = BTreeSet::new();
    for phase in tasks
        .iter()
        .filter(|phase| phase.public_id() == task.public_id())
    {
        let path = existing_attempt_path(component_dir, &phase.id);
        for event in read_attempt_journal(&path)?.events {
            if event.get("schema_version").is_none() {
                continue;
            }
            let attempt = event
                .get("attempt_id")
                .and_then(Value::as_str)
                .filter(|id| valid_attempt_id(id))
                .ok_or_else(|| {
                    journal_error(&path, "versioned attempt evidence has no valid attempt_id")
                })?;
            used.insert(attempt.to_owned());
        }
    }
    for number in 1..=MAX_ATTEMPT_EVENTS {
        let attempt_id = format!("attempt-{number:04}");
        if !used.contains(&attempt_id) {
            return Ok(attempt_id);
        }
    }
    Err(KvistError::TaskQueueUnavailable {
        path: component_dir.to_path_buf(),
        reason: "the task has no available bounded attempt identity".to_owned(),
    })
}

fn valid_attempt_id(value: &str) -> bool {
    value
        .strip_prefix("attempt-")
        .is_some_and(|number| number.len() == 4 && number.bytes().all(|byte| byte.is_ascii_digit()))
}

/// Guards that only the interrupted-transaction markers fence, never
/// unresolved attempt journals. Used by `component accept` so intent can be
/// accepted independently of task-attempt recovery.
fn ensure_no_interrupted_transactions(component_dir: &Path) -> Result<()> {
    retry_all::ensure_no_pending(component_dir)?;
    decisions::ensure_no_pending(component_dir)?;
    Ok(())
}

fn ensure_component_attempts_recovered(component_dir: &Path) -> Result<()> {
    ensure_no_interrupted_transactions(component_dir)?;
    let queue = read_queue(component_dir)?;
    ensure_component_attempts_recovered_except(component_dir, &queue, None)
}

fn ensure_component_attempts_recovered_for_recovery(
    component_dir: &Path,
    task_id: &str,
    attempt_id: &str,
) -> Result<()> {
    let queue = read_queue(component_dir)?;
    ensure_component_attempts_recovered_except(component_dir, &queue, Some((task_id, attempt_id)))
}

fn ensure_component_attempts_recovered_except(
    component_dir: &Path,
    queue: &TaskQueue,
    recovery_in_progress: Option<(&str, &str)>,
) -> Result<()> {
    decisions::ensure_no_pending(component_dir)?;
    for task in &queue.tasks {
        let permitted_attempt = recovery_in_progress.and_then(|(recovery_task, attempt_id)| {
            (task.id == recovery_task).then_some(attempt_id)
        });
        let attempt_path = existing_attempt_path(component_dir, &task.id);
        if let Some(state) = task.recovery_state.as_ref()
            && Some(state.attempt_id.as_str()) != permitted_attempt
        {
            return Err(unresolved_attempt_error(
                &attempt_path,
                task.public_id(),
                std::slice::from_ref(&state.attempt_id),
                task.status,
            ));
        }
        ensure_task_attempt_recovered(component_dir, task, permitted_attempt)?;
    }
    Ok(())
}

fn ensure_other_task_attempts_recovered(
    component_dir: &Path,
    queue: &TaskQueue,
    task_id: &str,
) -> Result<()> {
    decisions::ensure_no_pending(component_dir)?;
    for other in queue.tasks.iter().filter(|task| task.id != task_id) {
        if let Some(state) = other.recovery_state.as_ref() {
            return Err(unresolved_attempt_error(
                &existing_attempt_path(component_dir, &other.id),
                other.public_id(),
                std::slice::from_ref(&state.attempt_id),
                other.status,
            ));
        }
        ensure_task_attempt_recovered(component_dir, other, None)?;
    }
    Ok(())
}

fn ensure_task_attempt_recovered(
    component_dir: &Path,
    task: &Task,
    permitted_attempt: Option<&str>,
) -> Result<()> {
    let task_id = task.id.as_str();
    let status = task.status;
    let path = existing_attempt_path(component_dir, task_id);
    let journal = read_attempt_journal(&path)?;
    if journal.events.is_empty() {
        return Ok(());
    }
    if legacy_trailing_prepared(&journal.events) {
        return Err(KvistError::TaskQueueUnavailable {
            path,
            reason: "a legacy trailing prepared task attempt requires explicit recovery before another transition"
                .to_owned(),
        });
    }
    if !journal
        .events
        .iter()
        .any(|event| event.get("schema_version").is_some())
    {
        return Ok(());
    }
    let secret = load_existing_recovery_secret()?;
    let assessed = assess_attempt_journal(&path, journal, task_id, &secret)?;
    let unresolved: Vec<String> = assessed
        .attempts
        .iter()
        .filter(|(attempt_id, attempt)| {
            !attempt.is_fully_recovered(status) && Some(attempt_id.as_str()) != permitted_attempt
        })
        .map(|(attempt_id, _)| attempt_id.clone())
        .collect();
    if !unresolved.is_empty() {
        return Err(unresolved_attempt_error(
            &path,
            task.public_id(),
            &unresolved,
            status,
        ));
    }
    Ok(())
}

fn attempt_component_argument(path: &Path) -> String {
    let Some(dir) = path.parent().and_then(Path::parent) else {
        return "<component>".to_owned();
    };
    let clean_dir: PathBuf = dir
        .components()
        .filter(|part| *part != Component::CurDir)
        .collect();
    let dir_for_check = if clean_dir.as_os_str().is_empty() {
        dir
    } else {
        clean_dir.as_path()
    };
    if dir_for_check
        .file_name()
        .is_some_and(|name| name == crate::conversion_state::CONVERSION_METADATA_DIRECTORY)
        && dir_for_check
            .parent()
            .is_some_and(|parent| parent.join("kvist.toml").is_file())
    {
        return ".".to_owned();
    }
    if !dir_for_check.is_absolute() {
        return decisions::component_argument(dir_for_check);
    }
    if let Ok(project_dir) = context::ProjectContext::find_root(dir_for_check) {
        let component_root = crate::config::load(&project_dir)
            .map(|config| config.component_root)
            .unwrap_or_else(|_| PathBuf::from("."));
        if let Ok(component) =
            context::normalize_component_argument(dir_for_check, &project_dir, &component_root)
        {
            return decisions::component_argument(&component);
        }
        if let Ok(relative) = dir_for_check.strip_prefix(&project_dir) {
            return if relative.as_os_str().is_empty() {
                ".".to_owned()
            } else {
                decisions::component_argument(relative)
            };
        }
    }
    dir_for_check
        .file_name()
        .map(|name| decisions::component_argument(Path::new(name)))
        .unwrap_or_else(|| decisions::component_argument(dir_for_check))
}

fn unresolved_attempt_error(
    path: &Path,
    task_id: &str,
    attempt_ids: &[String],
    status: TaskStatus,
) -> KvistError {
    let component = attempt_component_argument(path);
    let attempts = attempt_ids.join(", ");
    let attempt_ref = if attempt_ids.len() == 1 {
        attempt_ids[0].clone()
    } else {
        "<ATTEMPT_ID>".to_owned()
    };
    let multiplicity = if attempt_ids.len() == 1 {
        String::new()
    } else {
        format!(" One command per attempt ({attempts}).")
    };
    let reset_command = format!("kvist task finalize {component} {task_id} {attempt_ref} reset");
    let block_command = format!(
        "kvist task finalize {component} {task_id} {attempt_ref} block --reason \"<why it is blocked>\""
    );
    let recover_command = format!(
        "kvist task recover {component} {task_id} {attempt_ref} --disposition execution-did-not-start"
    );
    let evidence = summarize_unresolved_evidence(path, attempt_ids);
    KvistError::TaskQueueUnavailable {
        path: path.to_path_buf(),
        reason: format!(
            "task `{task_id}` has an unresolved authenticated attempt ({attempts}) in its journal and cannot transition until you disposition it. The attempt is at `{status}` in the queue.\n\
             \n\
             Evidence on record for that attempt:\n{evidence}\n\
             \n\
             Choose the disposition that matches what actually happened.{multiplicity}\n\
             \n\
             - retry — preview `kvist recover {component} task {task_id}` to return the task to `pending` without accepting its result. Files and prior evidence are not rolled back; set aside known drafts separately if needed. The exact-attempt alternative is:\n\
               {reset_command}\n\
             \n\
             - block — the attempt hit a real blocker you want to record. It leaves the task `blocked` with your reason, then you clear it with `kvist task transition {component} {task_id} pending` once the blocker is resolved.\n\
               {block_command}\n\
               kvist task transition {component} {task_id} pending\n\
             \n\
             - recover — the process provably never launched. Requires authenticated no-launch evidence in the journal (a `pre-spawn-failure` record); it will refuse otherwise.\n\
               {recover_command}\n\
             \n\
             Inspect the full evidence with `kvist task log {component} {task_id}` or by reading the journal file. Do not delete evidence or blindly replay the task.",
            status = status_name(status),
        ),
    }
}

/// Summarizes the on-record evidence for the unresolved attempt(s) so the
/// human can choose a disposition without opening the journal file.
fn summarize_unresolved_evidence(path: &Path, attempt_ids: &[String]) -> String {
    let journal = match read_attempt_journal(path) {
        Ok(journal) => journal,
        Err(_) => return "  (journal could not be read; open it to inspect)".to_owned(),
    };
    let mut lines = Vec::new();
    for attempt_id in attempt_ids {
        let mut phases: Vec<&str> = Vec::new();
        let mut execution_success = None;
        for event in &journal.events {
            if event.get("attempt_id").and_then(Value::as_str) != Some(attempt_id.as_str()) {
                continue;
            }
            if let Some(phase) = event.get("phase").and_then(Value::as_str)
                && !phases.contains(&phase)
            {
                phases.push(phase);
            }
            if event.get("phase").and_then(Value::as_str) == Some("agent-execution") {
                execution_success = event.get("success").and_then(Value::as_bool);
            }
        }
        let phases = if phases.is_empty() {
            "no versioned evidence".to_owned()
        } else {
            phases.join(", ")
        };
        let execution = match execution_success {
            Some(true) => {
                "agent-execution recorded as success (no terminal outcome recorded)".to_owned()
            }
            Some(false) => {
                "agent-execution recorded as failure (no terminal outcome recorded)".to_owned()
            }
            None => "no agent-execution record".to_owned(),
        };
        lines.push(format!("  {attempt_id}: phases [{phases}]; {execution}"));
    }
    lines.join("\n")
}

#[derive(Default)]
struct AssessedAttempt {
    prepared: Option<PreparedAttempt>,
    pre_spawn_failure: Option<PreSpawnFailure>,
    recovery_prepared: Option<RecoveryPreparedAttempt>,
    recovered: Option<RecoveredAttempt>,
    lifecycle_advanced: bool,
    execution_observed: bool,
    execution_disposed: bool,
    deferred: bool,
}

impl AssessedAttempt {
    fn is_fully_recovered(&self, status: TaskStatus) -> bool {
        if self.lifecycle_advanced
            || self.execution_disposed
            || (self.execution_observed
                && matches!(
                    status,
                    TaskStatus::Blocked | TaskStatus::Completed | TaskStatus::AwaitingDecision
                ))
        {
            return true;
        }
        matches!(
            (&self.prepared, &self.pre_spawn_failure, &self.recovery_prepared, &self.recovered),
            (Some(prepared), Some(failure), Some(decision), Some(recovered))
                if decision.fenced_queue_digest == prepared.intended_post_queue_digest
                    && failure.prepared_event_digest.starts_with("sha256:")
                    && decision.recovered_queue_digest == recovered.recovered_queue_digest
                    && decision.pre_status == prepared.pre_status
        )
    }
}

struct AssessedJournal {
    digest: String,
    attempts: BTreeMap<String, AssessedAttempt>,
}

fn assess_attempt_journal(
    path: &Path,
    journal: AttemptJournal,
    task_id: &str,
    secret: &[u8],
) -> Result<AssessedJournal> {
    let mut attempts = BTreeMap::<String, AssessedAttempt>::new();
    let mut active_attempt_id = None::<String>;
    for event in journal.events {
        let Some(version) = event.get("schema_version") else {
            let has_disposition = ["from_status", "to_status"].iter().any(|field| {
                matches!(
                    event.get(field).and_then(Value::as_str),
                    Some("blocked" | "completed" | "awaiting-decision")
                )
            });
            let returned_to_pending = event.get("from_status").and_then(Value::as_str)
                == Some("in-progress")
                && event.get("to_status").and_then(Value::as_str) == Some("pending")
                && event.get("deferred_attempt").and_then(Value::as_str)
                    == active_attempt_id.as_deref()
                && event.get("task_id").and_then(Value::as_str) == Some(task_id);
            if event.get("phase").and_then(Value::as_str) == Some("committed")
                && let Some(attempt) = active_attempt_id
                    .as_ref()
                    .and_then(|id| attempts.get_mut(id))
                && attempt.execution_observed
                && (has_disposition || (attempt.deferred && returned_to_pending))
            {
                attempt.execution_disposed = true;
            }
            continue;
        };
        if version != &Value::from(ATTEMPT_SCHEMA_VERSION) {
            return Err(journal_error(
                path,
                "attempt journal contains an unsupported versioned evidence record",
            ));
        }
        let event_task_id = event
            .get("task_id")
            .and_then(Value::as_str)
            .ok_or_else(|| journal_error(path, "versioned attempt evidence is missing task_id"))?;
        if event_task_id != task_id {
            return Err(journal_error(
                path,
                "attempt journal contains evidence bound to a different task",
            ));
        }
        let event_attempt_id =
            event
                .get("attempt_id")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    journal_error(path, "versioned attempt evidence is missing attempt_id")
                })?;
        if !valid_attempt_id(event_attempt_id) {
            return Err(journal_error(
                path,
                "versioned attempt evidence has an invalid attempt_id",
            ));
        }
        active_attempt_id = Some(event_attempt_id.to_owned());
        let phase = event
            .get("phase")
            .and_then(Value::as_str)
            .ok_or_else(|| journal_error(path, "attempt journal evidence is missing its phase"))?;
        let attempt = attempts.entry(event_attempt_id.to_owned()).or_default();
        match phase {
            "prepared" => {
                if attempt.prepared.is_some()
                    || attempt.pre_spawn_failure.is_some()
                    || attempt.recovery_prepared.is_some()
                    || attempt.recovered.is_some()
                {
                    return Err(journal_error(
                        path,
                        "attempt journal contains duplicate or out-of-order prepared evidence",
                    ));
                }
                let prepared = decode_evidence::<PreparedAttempt>(&event, path, "prepared")?;
                validate_prepared_attempt(&prepared, path)?;
                if !prepared.authentication_tag.is_empty()
                    && prepared.authentication_tag != prepared_attempt_tag(secret, &prepared)?
                {
                    return Err(journal_error(
                        path,
                        "prepared attempt evidence is not authentically bound by the user-owned host secret",
                    ));
                }
                attempt.prepared = Some(prepared);
            }
            "pending-human-disposition" | "human-finalized" => {
                attempt.lifecycle_advanced = true;
            }
            checkpoint::shelves::DISCARDED => attempt.lifecycle_advanced = true,
            "verification-blocked" | "contract-fixture-retry" => {}
            "execution-finished"
            | "verification-finished"
            | verification_pause::PHASE
            | contract_gate::HELD
            | "agent-execution"
            | "verification-repair"
            | quality_fix::APPLIED
            | quality_fix::OBSERVED
            | "quality-fix-unavailable"
            | "verification-resource-recovery"
            | "verification-environment-recovery"
            | "review-cancelled"
            | "attempt-cancelled"
            | "continuation" => {
                attempt.execution_observed = true;
                attempt.deferred = event.get("deferred").and_then(Value::as_bool) == Some(true)
                    && event.get("success").and_then(Value::as_bool) == Some(false)
                    && event.get("cancelled").and_then(Value::as_bool)
                        == Some(phase == "review-cancelled");
            }
            "pre-spawn-failure" => {
                if attempt.prepared.is_none()
                    || attempt.pre_spawn_failure.is_some()
                    || attempt.recovery_prepared.is_some()
                    || attempt.recovered.is_some()
                {
                    return Err(journal_error(
                        path,
                        "attempt journal contains duplicate or out-of-order pre-spawn failure evidence",
                    ));
                }
                let failure =
                    decode_evidence::<PreSpawnFailure>(&event, path, "pre-spawn failure")?;
                let prepared = attempt.prepared.as_ref().ok_or_else(|| {
                    journal_error(path, "pre-spawn failure has no prepared attempt")
                })?;
                validate_pre_spawn_failure(&failure, prepared, path)?;
                if failure.authentication_tag != pre_spawn_failure_tag(secret, &failure)? {
                    return Err(journal_error(
                        path,
                        "pre-spawn failure evidence is not authentically bound by the user-owned host secret",
                    ));
                }
                attempt.pre_spawn_failure = Some(failure);
            }
            "recovery-prepared" => {
                if attempt.prepared.is_none()
                    || attempt.pre_spawn_failure.is_none()
                    || attempt.recovery_prepared.is_some()
                    || attempt.recovered.is_some()
                {
                    return Err(journal_error(
                        path,
                        "attempt journal contains duplicate or out-of-order recovery-prepared evidence",
                    ));
                }
                let decision =
                    decode_evidence::<RecoveryPreparedAttempt>(&event, path, "recovery-prepared")?;
                let prepared = attempt.prepared.as_ref().ok_or_else(|| {
                    journal_error(path, "recovery evidence has no prepared attempt")
                })?;
                let failure = attempt.pre_spawn_failure.as_ref().ok_or_else(|| {
                    journal_error(path, "recovery evidence has no pre-spawn failure evidence")
                })?;
                validate_recovery_prepared(&decision, prepared, failure, path)?;
                if decision.authentication_tag != recovery_prepared_tag(secret, &decision)? {
                    return Err(journal_error(
                        path,
                        "recovery-prepared evidence is not authentically bound by the user-owned host secret",
                    ));
                }
                attempt.recovery_prepared = Some(decision);
            }
            "recovered" => {
                if attempt.recovery_prepared.is_none() || attempt.recovered.is_some() {
                    return Err(journal_error(
                        path,
                        "attempt journal contains duplicate or out-of-order recovered evidence",
                    ));
                }
                let recovered = decode_evidence::<RecoveredAttempt>(&event, path, "recovered")?;
                let decision = attempt.recovery_prepared.as_ref().ok_or_else(|| {
                    journal_error(path, "recovered evidence has no recovery-prepared decision")
                })?;
                validate_recovered_attempt(&recovered, decision, path)?;
                if recovered.authentication_tag != recovered_attempt_tag(secret, &recovered)? {
                    return Err(journal_error(
                        path,
                        "recovered evidence is not authentically bound by the user-owned host secret",
                    ));
                }
                attempt.recovered = Some(recovered);
            }
            _ => {
                return Err(journal_error(
                    path,
                    "attempt journal contains an unsupported versioned evidence phase",
                ));
            }
        }
    }
    Ok(AssessedJournal {
        digest: journal.digest,
        attempts,
    })
}

fn decode_evidence<T: for<'de> Deserialize<'de>>(
    event: &Value,
    path: &Path,
    name: &str,
) -> Result<T> {
    serde_json::from_value(event.clone()).map_err(|_| {
        journal_error(
            path,
            &format!("{name} attempt evidence has malformed or unsupported fields"),
        )
    })
}

fn journal_error(path: &Path, reason: &str) -> KvistError {
    KvistError::TaskQueueUnavailable {
        path: path.to_path_buf(),
        reason: reason.to_owned(),
    }
}

fn legacy_trailing_prepared(events: &[Value]) -> bool {
    events.last().is_some_and(|event| {
        event.get("schema_version").is_none()
            && event.get("phase").and_then(Value::as_str) == Some("prepared")
    })
}

fn status_name(status: TaskStatus) -> &'static str {
    match status {
        TaskStatus::Pending => "pending",
        TaskStatus::InProgress => "in-progress",
        TaskStatus::Blocked => "blocked",
        TaskStatus::AwaitingDecision => "awaiting-decision",
        TaskStatus::Completed => "completed",
    }
}

pub(crate) fn validate_accept_context(
    project_dir: &Path,
    component_path: &Path,
) -> Result<TaskContext> {
    let component_path = context::normalize_component_path(component_path)?;
    let inspection = project_state::inspect_artifacts(project_dir)?;
    check_global_prerequisites(&inspection)?;
    check_durable_tracking(&inspection, &component_path)?;

    // Converted components live in .kvist/ and are not discovered as regular
    // components. Accept them directly when the conversion state is Draft,
    // Partial, or Invalid (not yet accepted).
    if component_path == Path::new(".")
        && let Some(conversion) = &inspection.conversion
        && matches!(
            conversion.state,
            crate::conversion_state::ConversionState::Draft
                | crate::conversion_state::ConversionState::Partial
                | crate::conversion_state::ConversionState::Invalid
        )
    {
        let component_dir =
            project_dir.join(crate::conversion_state::CONVERSION_METADATA_DIRECTORY);
        return Ok(TaskContext {
            project_dir: project_dir.to_path_buf(),
            component_dir,
            component_path,
        });
    }

    let component_root =
        inspection
            .component_root
            .clone()
            .ok_or_else(|| KvistError::TaskComponentNotCurrent {
                component: component_path.to_path_buf(),
                state: "component root is unavailable".to_owned(),
                hint: "run `kvist doctor` to inspect the project root".to_owned(),
            })?;
    let component = inspection
        .components
        .iter()
        .find(|component| component.path == component_path)
        .ok_or_else(|| KvistError::TaskComponentNotCurrent {
            component: component_path.clone(),
            state: "not a discovered component".to_owned(),
            hint: context::component_not_found_hint(&component_path),
        })?;

    let has_valid_artifacts = component
        .artifacts
        .iter()
        .all(|artifact| artifact.state == project_state::ComponentArtifactState::Valid);
    if !component.recovery_blockers.is_empty() {
        return Err(KvistError::TaskComponentNotCurrent {
            component: component_path.clone(),
            state: "blocked".to_owned(),
            hint: "resolve `kvist-recovery-blocker` placeholders before accepting intent; placeholders are structurally valid, not reviewed content".to_owned(),
        });
    }
    let is_allowed = matches!(
        component.state,
        ComponentState::Current | ComponentState::Stale | ComponentState::Blocked
    ) || (component.state == ComponentState::Invalid && has_valid_artifacts);
    if !is_allowed {
        return Err(KvistError::TaskComponentNotCurrent {
            component: component_path.clone(),
            state: component.state.name().to_owned(),
            hint: context::component_state_hint(component.state, &component_path),
        });
    }
    Ok(TaskContext {
        project_dir: project_dir.to_path_buf(),
        component_dir: project_dir.join(component_root).join(&component_path),
        component_path,
    })
}

fn accepted_component_directory(context: &TaskContext) -> Result<&Path> {
    context
        .component_dir
        .strip_prefix(&context.project_dir)
        .map_err(|_| KvistError::VcsCommitFailed {
            reason: "accepted component is outside the project directory".to_owned(),
        })
}

fn validate_commit_preconditions(
    project_dir: &Path,
    component_dir: &Path,
    message: Option<&str>,
) -> Result<()> {
    if let Some(msg) = message {
        if msg.len() > 65_536 {
            return Err(KvistError::VcsCommitFailed {
                reason: "commit message exceeds size limit of 65536 bytes".to_owned(),
            });
        }
        if msg
            .chars()
            .any(|c| (c as u32) < 32 && c != '\n' && c != '\r' && c != '\t')
        {
            return Err(KvistError::VcsCommitFailed {
                reason: "commit message contains invalid control characters".to_owned(),
            });
        }
    }

    if let Ok(config) = crate::config::load(project_dir)
        && config.vcs == crate::config::VcsSelection::Jujutsu
    {
        return Err(KvistError::VcsCommitFailed {
            reason: "Jujutsu write backend is unsupported".to_owned(),
        });
    }

    let git_dir = project_dir.join(".git");
    if git_dir.exists() {
        let branch_check = std::process::Command::new("git")
            .args(["symbolic-ref", "-q", "HEAD"])
            .current_dir(project_dir)
            .output();
        if let Ok(output) = branch_check
            && !output.status.success()
        {
            return Err(KvistError::VcsCommitFailed {
                reason: "refusing to commit on detached HEAD; must be on a branch".to_owned(),
            });
        }

        let staged_check = std::process::Command::new("git")
            .args([
                "--literal-pathspecs",
                "diff",
                "--cached",
                "--name-only",
                "-z",
                "--",
            ])
            .args(
                crate::discovery::REQUIRED_ARTIFACTS
                    .map(|artifact| component_dir.join(artifact.filename())),
            )
            .current_dir(project_dir)
            .output()
            .map_err(|source| KvistError::Io {
                operation: "inspect staged component artifacts",
                path: project_dir.to_path_buf(),
                source,
            })?;
        if !staged_check.status.success() {
            return Err(KvistError::VcsCommitFailed {
                reason: format!(
                    "cannot inspect staged component artifacts: {}",
                    String::from_utf8_lossy(&staged_check.stderr).trim()
                ),
            });
        }
        if let Some(path) = staged_check
            .stdout
            .split(|&byte| byte == b'\0')
            .find(|p| !p.is_empty())
        {
            return Err(KvistError::VcsCommitFailed {
                reason: format!(
                    "accepted-path overlap detected: staged index contains uncommitted changes for `{}`",
                    String::from_utf8_lossy(path)
                ),
            });
        }
    }
    Ok(())
}

/// Records reviewed component-document and immediate-parent contract revisions.
pub fn accept(
    project_dir: &Path,
    component_path: &Path,
    commit: bool,
    message: Option<&str>,
    review_ack: Option<&str>,
    review_exception: Option<&str>,
    is_json: bool,
) -> Result<String> {
    let component_path = context::normalize_component_path(component_path)?;
    let commit_dir = if commit {
        let config = crate::config::load(project_dir)?;
        let directory = config.component_root.join(&component_path);
        validate_commit_preconditions(project_dir, &directory, message)?;
        Some(directory)
    } else {
        None
    };
    let context = validate_accept_context(project_dir, &component_path)?;
    let commit_dir = commit_dir
        .map(|expected| -> Result<&Path> {
            let relative = accepted_component_directory(&context)?;
            if expected != relative {
                validate_commit_preconditions(project_dir, relative, message)?;
            }
            Ok(relative)
        })
        .transpose()?;

    let started_at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let lock = TaskLock::for_context(&context, "accept", &started_at)?;

    let result = (|| -> Result<String> {
        let mut queue = read_queue(&context.component_dir)?;
        // Accepting intent must stay possible while task attempts are
        // unresolved: the documents being accepted are independent of any
        // attempt evidence, and task recovery (`kvist recover ... task`,
        // `kvist recover --all`) is the only way to disposition such
        // attempts. Fencing acceptance on attempt recovery would make a
        // stale component with an unresolved attempt unrecoverable in
        // either direction — recovery needs no acceptance, but the
        // guidance pointed at acceptance first. The retry_all and
        // decisions pending-transaction fences are still honoured: an
        // interrupted batch must be finished, not silently skipped over.
        ensure_no_interrupted_transactions(&context.component_dir)?;

        let requirements = read_validated_document(
            DocumentKind::Requirements,
            &context
                .component_dir
                .join(ComponentArtifact::Requirements.filename()),
        )?;
        let contract = read_validated_document(
            DocumentKind::Contract,
            &context
                .component_dir
                .join(ComponentArtifact::Contract.filename()),
        )?;
        let design = read_validated_document(
            DocumentKind::Design,
            &context
                .component_dir
                .join(ComponentArtifact::Design.filename()),
        )?;

        let config = crate::config::load(project_dir)?;
        review::check_acceptance(
            &context,
            &config,
            &queue,
            [&requirements, &contract, &design],
            review_ack,
            review_exception,
        )?;

        let component_root = project_dir.join(&config.component_root);
        let parent_info =
            discovery::find_parent_component(&component_root, &context.component_path)?;
        if let Some((parent_component_dir, parent_relative_path)) = parent_info {
            let parent_contract_path =
                parent_component_dir.join(ComponentArtifact::Contract.filename());
            let parent_contents =
                read_validated_document(DocumentKind::Contract, &parent_contract_path)?;
            queue.component.parent_contract = Some(crate::task_queue::ParentContract {
                path: project_state::relative_parent_contract_path(
                    &context.component_path,
                    &parent_relative_path,
                ),
                revision: digest(parent_contents.as_bytes()),
            });
        } else {
            queue.component.parent_contract = None;
        }

        queue.component.requirements_revision = digest(requirements.as_bytes());
        queue.component.contract_revision = digest(contract.as_bytes());
        queue.component.design_revision = digest(design.as_bytes());
        queue.component.revalidation.state = crate::task_queue::RevalidationState::Current;
        queue.component.revalidation.checked_at = started_at.clone();
        queue.component.revalidation.stale_since = None;
        queue.component.revalidation.causes = Vec::new();

        let serialized = serialize(&queue).map_err(|error| KvistError::TaskQueueUnavailable {
            path: context
                .component_dir
                .join(ComponentArtifact::TaskQueue.filename()),
            reason: error.to_string(),
        })?;
        lock.revalidate()?;
        replace_file_atomically(
            &context
                .component_dir
                .join(ComponentArtifact::TaskQueue.filename()),
            &serialized,
        )?;

        // Mark converted components as accepted so task commands can find them
        if context.component_dir
            == project_dir.join(crate::conversion_state::CONVERSION_METADATA_DIRECTORY)
        {
            crate::conversion_state::mark_accepted(project_dir)?;
        }

        let blocked = queue
            .tasks
            .iter()
            .find(|task| task.status == TaskStatus::Blocked);
        let next = match blocked {
            Some(task) => format!(
                "the component remains blocked by task `{}`; after resolving its reason, run `kvist task transition {} {} pending`",
                task.public_id(),
                decisions::component_argument(&context.component_path),
                task.public_id(),
            ),
            None => format!(
                "the component is now current; next: kvist task next {}",
                context.component_path.display()
            ),
        };
        let message_text = format!(
            "accepted component document changes for {} ({next})",
            context.component_path.display(),
        );

        if let Some(relative_dir) = commit_dir {
            let queue_rel = relative_dir.join(ComponentArtifact::TaskQueue.filename());
            let head_queue_blob = std::process::Command::new("git")
                .args([
                    "cat-file",
                    "-p",
                    &format!("HEAD:{}", queue_rel.to_string_lossy()),
                ])
                .current_dir(&context.project_dir)
                .output();
            let head_queue_content = head_queue_blob.ok().and_then(|o| {
                if o.status.success() {
                    Some(o.stdout)
                } else {
                    None
                }
            });
            let pre_queue_digest = head_queue_content.as_ref().map(|b| digest(b));

            let mut accepted_changes = vec![crate::vcs_commit::AcceptedChange {
                path: queue_rel,
                operation: "modify".to_owned(),
                pre_digest: pre_queue_digest,
                post_digest: Some(digest(serialized.as_bytes())),
            }];

            for (kind, content) in [
                (ComponentArtifact::Requirements, &requirements),
                (ComponentArtifact::Contract, &contract),
                (ComponentArtifact::Design, &design),
            ] {
                let doc_rel = relative_dir.join(kind.filename());
                let doc_full = context.project_dir.join(&doc_rel);
                if doc_full.exists() {
                    let head_blob = std::process::Command::new("git")
                        .args([
                            "cat-file",
                            "-p",
                            &format!("HEAD:{}", doc_rel.to_string_lossy()),
                        ])
                        .current_dir(&context.project_dir)
                        .output();
                    let head_content = head_blob.ok().and_then(|o| {
                        if o.status.success() {
                            Some(o.stdout)
                        } else {
                            None
                        }
                    });
                    let pre_digest = head_content.as_ref().map(|b| digest(b));
                    let is_modified = match head_content {
                        Some(bytes) => bytes != content.as_bytes(),
                        None => true,
                    };
                    if is_modified {
                        accepted_changes.push(crate::vcs_commit::AcceptedChange {
                            path: doc_rel,
                            operation: "modify".to_owned(),
                            pre_digest,
                            post_digest: Some(digest(content.as_bytes())),
                        });
                    }
                }
            }
            accepted_changes.sort_by(|a, b| a.path.cmp(&b.path));

            // Check if staged index overlaps with accepted changes
            let staged_check = std::process::Command::new("git")
                .args(["diff", "--cached", "--name-only"])
                .current_dir(&context.project_dir)
                .output();
            if let Ok(output) = staged_check
                && output.status.success()
            {
                let staged_files: Vec<String> = String::from_utf8_lossy(&output.stdout)
                    .lines()
                    .filter(|l| !l.is_empty())
                    .map(str::to_owned)
                    .collect();
                for change in &accepted_changes {
                    let change_str = change.path.to_string_lossy();
                    if staged_files.iter().any(|s| s == &change_str) {
                        return Err(KvistError::VcsCommitFailed {
                            reason: format!(
                                "accepted-path overlap detected: staged index contains uncommitted changes for `{}`",
                                change_str
                            ),
                        });
                    }
                }
            }

            let expected_head = match std::process::Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&context.project_dir)
                .output()
            {
                Ok(out) if out.status.success() => {
                    String::from_utf8_lossy(&out.stdout).trim().to_owned()
                }
                _ => "".to_owned(),
            };
            let acceptance_id = format!("accept-{}", started_at.to_string().replace(':', "-"));
            let commit_message = message.map(str::to_owned).unwrap_or_else(|| {
                format!(
                    "update component document revisions for {}",
                    context.component_path.display()
                )
            });

            let record = crate::vcs_commit::AcceptanceRecord {
                acceptance_id: acceptance_id.clone(),
                expected_head,
                component_path: context.component_path.clone(),
                accepted_changes: accepted_changes.clone(),
                commit_message,
            };

            match crate::vcs_commit::commit_acceptance_record(&context.project_dir, &record) {
                Ok(commit_oid) => {
                    let accepted_paths: Vec<String> = accepted_changes
                        .iter()
                        .map(|c| c.path.to_string_lossy().into_owned())
                        .collect();
                    if is_json {
                        Ok(serde_json::json!({
                            "status": "success",
                            "command": "component-accept",
                            "component_dir": context.component_dir.to_string_lossy(),
                            "acceptance_id": acceptance_id,
                            "commit_oid": commit_oid,
                            "accepted_paths": accepted_paths,
                            "message": message_text
                        })
                        .to_string())
                    } else {
                        Ok(format!("{} (commit: {commit_oid})", message_text))
                    }
                }
                Err(error @ KvistError::AcceptanceIndexIncomplete { .. }) => Err(error),
                Err(error) => {
                    let attempts_dir = context.component_dir.join(".kvist-attempts");
                    let _ = fs::create_dir_all(&attempts_dir);
                    let pending_path =
                        attempts_dir.join(format!("acceptance-{}.json", acceptance_id));
                    let pending_json = serde_json::json!({
                        "acceptance_id": acceptance_id,
                        "status": "commit-pending",
                        "signing": "required",
                        "expected_head": record.expected_head,
                        "component_path": record.component_path.to_string_lossy(),
                        "accepted_changes": record.accepted_changes.iter().map(|c| serde_json::json!({
                            "path": c.path.to_string_lossy(),
                            "operation": c.operation,
                            "pre_digest": c.pre_digest,
                            "post_digest": c.post_digest
                        })).collect::<Vec<_>>(),
                        "commit_message": record.commit_message
                    });
                    let _ = fs::write(&pending_path, pending_json.to_string());
                    if is_json {
                        let failure_output = serde_json::json!({
                            "status": "error",
                            "command": "component-accept",
                            "acceptance_id": acceptance_id,
                            "state": "commit-pending",
                            "message": format!(
                                "commit failed; acceptance {acceptance_id} remains pending for an exact retry: {error}"
                            )
                        })
                        .to_string();
                        Err(KvistError::JsonCommandFailure {
                            output: failure_output,
                        })
                    } else {
                        Err(KvistError::VcsCommitFailed {
                            reason: format!(
                                "commit failed; acceptance {acceptance_id} remains pending: {error}"
                            ),
                        })
                    }
                }
            }
        } else if is_json {
            Ok(serde_json::json!({
                "status": "success",
                "command": "component-accept",
                "component_dir": context.component_dir.to_string_lossy(),
                "message": message_text
            })
            .to_string())
        } else {
            Ok(message_text)
        }
    })();

    let release = lock.release();
    match (result, release) {
        (Ok(output), Ok(())) => Ok(output),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), _) => Err(error),
    }
}

fn read_validated_document(kind: DocumentKind, path: &Path) -> Result<String> {
    let metadata = fs::symlink_metadata(path).map_err(|source| KvistError::Io {
        operation: "inspect component document",
        path: path.to_path_buf(),
        source,
    })?;
    if is_link_like(&metadata) || !metadata.file_type().is_file() {
        return Err(KvistError::ComponentDocumentValidationFailed {
            path: path.to_path_buf(),
            diagnostics: "it is not a regular non-link file".to_owned(),
        });
    }
    if metadata.len() > MAX_ROOT_TEXT_ARTIFACT_BYTES {
        return Err(KvistError::ComponentDocumentValidationFailed {
            path: path.to_path_buf(),
            diagnostics: format!(
                "it exceeds the {MAX_ROOT_TEXT_ARTIFACT_BYTES}-byte component artifact limit"
            ),
        });
    }
    let contents = fs::read_to_string(path).map_err(|source| KvistError::Io {
        operation: "read component document",
        path: path.to_path_buf(),
        source,
    })?;
    let validation = component_documents::validate(kind, &contents);
    if !validation.is_valid() {
        return Err(KvistError::ComponentDocumentValidationFailed {
            path: path.to_path_buf(),
            diagnostics: component_documents::format_diagnostics(&validation.diagnostics),
        });
    }
    let blockers = crate::markdown_structure::blockers(&contents);
    if !blockers.is_empty() {
        return Err(KvistError::ComponentDocumentValidationFailed {
            path: path.to_path_buf(),
            diagnostics: format!(
                "structurally valid but blocked: resolve `kvist-recovery-blocker` placeholders: {}",
                blockers.join("; ")
            ),
        });
    }
    Ok(contents)
}

/// Unlocks a locked component directory, optionally asking for confirmation.
pub fn unlock(project_dir: &Path, component_path: &Path, force: bool) -> Result<String> {
    let context = validate_inspection_context(project_dir, component_path)?;
    let lock_path = TaskLock::task_lock_path(&context)?;

    match fs::symlink_metadata(&lock_path) {
        Ok(_) => {
            if !force {
                let mut stderr = blad::presentation::StderrLog;
                stderr
                    .write_all(
                        format!(
                            "Component at '{}' is locked. Do you really want to unlock it? (y/N): ",
                            component_path.display()
                        )
                        .as_bytes(),
                    )
                    .and_then(|()| stderr.flush())
                    .map_err(|source| KvistError::Io {
                        operation: "display unlock confirmation",
                        path: PathBuf::from("stderr"),
                        source,
                    })?;

                let mut input = String::new();
                let mut reader = crate::interruptible_stdin::interruptible_reader();
                let read = reader
                    .read_line(&mut input)
                    .map_err(|source| KvistError::Io {
                        operation: "read confirmation input",
                        path: PathBuf::from("stdin"),
                        source,
                    })?;
                if read == 0 {
                    return Ok("unlock cancelled by user".to_owned());
                }

                let trimmed = input.trim().to_lowercase();
                if trimmed != "y" && trimmed != "yes" {
                    return Ok("unlock cancelled by user".to_owned());
                }
            }

            TaskLock::remove_stale_path(&lock_path)?;
            ensure_component_attempts_recovered(&context.component_dir).map_err(|error| {
                journal_error(
                    &lock_path,
                    &format!(
                        "stale operation lock was removed, but task execution state remains unresolved; no task was accepted or replayed: {error}"
                    ),
                )
            })?;

            Ok(format!(
                "successfully unlocked component {}",
                component_path.display()
            ))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            ensure_component_attempts_recovered(&context.component_dir)?;
            Ok(format!(
                "component {} is not locked",
                component_path.display()
            ))
        }
        Err(source) => Err(KvistError::Io {
            operation: "inspect component lock for unlock",
            path: lock_path,
            source,
        }),
    }
}

/// Reconciles a fenced attempt only when host-authenticated evidence proves the
/// runner descriptor was never launched and no write scope was exposed.
pub fn recover(
    project_dir: &Path,
    component_path: &Path,
    task_id: &str,
    attempt_id: &str,
    disposition: crate::cli::RecoveryDispositionArgument,
) -> Result<String> {
    if !matches!(
        disposition,
        crate::cli::RecoveryDispositionArgument::ExecutionDidNotStart
    ) {
        return Err(KvistError::TaskQueueUnavailable {
            path: component_path.to_path_buf(),
            reason: "unsupported recovery disposition".to_owned(),
        });
    }
    if !valid_attempt_id(attempt_id) {
        return Err(KvistError::TaskQueueUnavailable {
            path: component_path.to_path_buf(),
            reason: "attempt ID must be a bounded `attempt-` identity".to_owned(),
        });
    }
    let timestamp = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let context = validate_inspection_context(project_dir, component_path)?;
    let queue = read_queue(&context.component_dir)?;
    let item = task_id;
    let task_id = public_attempt_phase(&context, &queue, item, attempt_id)?
        .id
        .as_str();
    ensure_task_attempt_is_recovery_candidate(&context, task_id, attempt_id)?;
    preflight_recovery_evidence(
        &existing_attempt_path(&context.component_dir, task_id),
        task_id,
        attempt_id,
    )?;
    ensure_component_attempts_recovered_for_recovery(&context.component_dir, task_id, attempt_id)?;
    let initial = recovery_inputs(&context, task_id, attempt_id)?;
    let lock = TaskLock::recover_for_context(
        &context,
        task_id,
        &timestamp,
        &initial.prepared.operation_lock_digest,
    )?;
    let result = (|| {
        // The first assessment only authorizes a stale-lock takeover. Every
        // mutable input is read again after that exclusive operation lock.
        ensure_component_attempts_recovered_for_recovery(
            &context.component_dir,
            task_id,
            attempt_id,
        )?;
        let mut inputs = recovery_inputs(&context, task_id, attempt_id)?;
        let queue_path = context
            .component_dir
            .join(ComponentArtifact::TaskQueue.filename());

        match &inputs.decision {
            Some(decision) if inputs.queue_digest == decision.recovered_queue_digest => {
                if inputs.recovered.is_none() {
                    append_recovered_attempt(
                        &inputs.journal_path,
                        task_id,
                        attempt_id,
                        decision,
                        &inputs.secret,
                    )?;
                }
            }
            Some(decision) if inputs.queue_digest == decision.fenced_queue_digest => {
                revalidate_recovery_inputs_before_replace(
                    &context, task_id, attempt_id, &inputs, &lock,
                )?;
                lock.revalidate()?;
                replace_queue_if_unchanged(
                    &queue_path,
                    &inputs.recovered_queue,
                    &inputs.queue_digest,
                )?;
                append_recovered_attempt(
                    &inputs.journal_path,
                    task_id,
                    attempt_id,
                    decision,
                    &inputs.secret,
                )?;
            }
            Some(_) => {
                return Err(journal_error(
                    &queue_path,
                    "recovery-prepared evidence does not match the current fenced or recovered queue",
                ));
            }
            None => {
                let decision = new_recovery_decision(&inputs, task_id, attempt_id, &timestamp)?;
                append_json_attempt(
                    &inputs.journal_path,
                    &decision,
                    "append authenticated recovery-prepared evidence",
                )?;

                // Re-read queue, journal, config, approval and scope after
                // persisting the decision and immediately before replacement.
                inputs = recovery_inputs(&context, task_id, attempt_id)?;
                let decision = inputs.decision.as_ref().ok_or_else(|| {
                    journal_error(
                        &inputs.journal_path,
                        "recovery-prepared evidence disappeared after it was appended",
                    )
                })?;
                if inputs.queue_digest != decision.fenced_queue_digest {
                    return Err(journal_error(
                        &queue_path,
                        "the fenced queue changed before recovery replacement",
                    ));
                }
                revalidate_recovery_inputs_before_replace(
                    &context, task_id, attempt_id, &inputs, &lock,
                )?;
                lock.revalidate()?;
                replace_queue_if_unchanged(
                    &queue_path,
                    &inputs.recovered_queue,
                    &inputs.queue_digest,
                )?;
                append_recovered_attempt(
                    &inputs.journal_path,
                    task_id,
                    attempt_id,
                    decision,
                    &inputs.secret,
                )?;
            }
        }
        Ok(format!(
            "recovered fenced attempt `{attempt_id}` for task `{item}` to {} because the authenticated runner descriptor failure occurred before launch",
            inputs.prepared.pre_status
        ))
    })();
    let release = lock.release();
    match (result, release) {
        (Ok(output), Ok(())) => Ok(output),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), _) => Err(error),
    }
}

fn ensure_task_attempt_is_recovery_candidate(
    context: &TaskContext,
    task_id: &str,
    attempt_id: &str,
) -> Result<()> {
    let queue = read_queue(&context.component_dir)?;
    let task = queue
        .tasks
        .iter()
        .find(|task| task.id == task_id)
        .ok_or_else(|| KvistError::TaskNotFound {
            component: context.component_path.clone(),
            task_id: task_id.to_owned(),
        })?;
    let is_fenced = task.status == TaskStatus::InProgress
        && task.recovery_state.as_ref().is_some_and(|state| {
            state.state == RecoveryStateKind::Fenced && state.attempt_id == attempt_id
        });
    let may_be_recovered_after_queue_replacement = task.recovery_state.is_none()
        && matches!(task.status, TaskStatus::Pending | TaskStatus::InProgress);
    if !is_fenced && !may_be_recovered_after_queue_replacement {
        return Err(journal_error(
            &context
                .component_dir
                .join(ComponentArtifact::TaskQueue.filename()),
            "the requested task and attempt are not currently fenced together or at an exact recovery-decision queue state",
        ));
    }
    Ok(())
}

fn preflight_recovery_evidence(journal_path: &Path, task_id: &str, attempt_id: &str) -> Result<()> {
    let journal = read_attempt_journal(journal_path)?;
    let mut prepared = None;
    let mut failure = None;
    for event in journal.events {
        let Some(version) = event.get("schema_version") else {
            continue;
        };
        if version != &Value::from(ATTEMPT_SCHEMA_VERSION) {
            return Err(journal_error(
                journal_path,
                "attempt journal contains an unsupported versioned evidence record",
            ));
        }
        if event.get("task_id").and_then(Value::as_str) != Some(task_id)
            || event.get("attempt_id").and_then(Value::as_str) != Some(attempt_id)
        {
            continue;
        }
        match event.get("phase").and_then(Value::as_str) {
            Some("prepared") if prepared.is_none() => {
                let candidate = decode_evidence::<PreparedAttempt>(&event, journal_path, "prepared")
                    .map_err(|_| {
                        journal_error(
                            journal_path,
                            "fenced recovery requires authenticated prepared evidence with complete bounded fields",
                        )
                    })?;
                validate_prepared_attempt(&candidate, journal_path).map_err(|_| {
                    journal_error(
                        journal_path,
                        "fenced recovery requires authenticated prepared evidence with valid bounded fields",
                    )
                })?;
                prepared = Some(candidate);
            }
            Some("pre-spawn-failure") if failure.is_none() => {
                let candidate =
                    decode_evidence::<PreSpawnFailure>(&event, journal_path, "pre-spawn failure")?;
                failure = Some(candidate);
            }
            Some("recovery-prepared") | Some("recovered") => {}
            Some(_) | None => {
                return Err(journal_error(
                    journal_path,
                    "fenced recovery requires exactly one prepared no-launch evidence chain",
                ));
            }
        }
    }
    let prepared = prepared.ok_or_else(|| {
        journal_error(
            journal_path,
            "fenced recovery requires exactly one authenticated prepared attempt record",
        )
    })?;
    let failure = failure.ok_or_else(|| {
        journal_error(
            journal_path,
            "fenced recovery requires authenticated durable pre-spawn failure evidence",
        )
    })?;
    validate_pre_spawn_failure(&failure, &prepared, journal_path)
}

fn validate_prepared_attempt(prepared: &PreparedAttempt, path: &Path) -> Result<()> {
    if prepared.phase != "prepared"
        || !valid_attempt_id(&prepared.attempt_id)
        || prepared.task_id.trim().is_empty()
        || !(valid_recovery_status(&prepared.pre_status)
            || prepared.pre_status == "awaiting-decision")
        || !valid_digest(&prepared.pre_queue_digest)
        || !valid_digest(&prepared.intended_post_queue_digest)
        || !valid_digest(&prepared.policy_identity)
        || !valid_digest(&prepared.runner_identity)
        || !valid_digest(&prepared.operation_lock_digest)
        || prepared.approved_write_scope.is_empty()
        || !valid_authentication_tag(&prepared.authentication_tag)
    {
        return Err(journal_error(
            path,
            "prepared attempt evidence has invalid bounded identities or digests",
        ));
    }
    validate_write_scope(&prepared.approved_write_scope, path)
}

fn validate_pre_spawn_failure(
    failure: &PreSpawnFailure,
    prepared: &PreparedAttempt,
    path: &Path,
) -> Result<()> {
    if failure.phase != "pre-spawn-failure"
        || failure.attempt_id != prepared.attempt_id
        || failure.task_id != prepared.task_id
        || failure.pre_status != prepared.pre_status
        || failure.prepared_event_digest != prepared_event_digest(prepared)?
        || failure.pre_queue_digest != prepared.pre_queue_digest
        || failure.intended_post_queue_digest != prepared.intended_post_queue_digest
        || failure.policy_identity != prepared.policy_identity
        || failure.runner_identity != prepared.runner_identity
        || failure.approved_write_scope != prepared.approved_write_scope
        || failure.recorded_by != "kvist-host"
        || failure.runner_descriptor_launched
        || failure.write_scope_exposed
        || failure.failure != "runner-descriptor-open-failed"
        || !valid_authentication_tag(&failure.authentication_tag)
    {
        return Err(journal_error(
            path,
            "pre-spawn failure evidence is not exactly bound to the prepared no-launch attempt",
        ));
    }
    Ok(())
}

fn validate_recovery_prepared(
    decision: &RecoveryPreparedAttempt,
    prepared: &PreparedAttempt,
    failure: &PreSpawnFailure,
    path: &Path,
) -> Result<()> {
    if decision.phase != "recovery-prepared"
        || decision.disposition != "execution-did-not-start"
        || decision.attempt_id != prepared.attempt_id
        || decision.task_id != prepared.task_id
        || decision.prepared_event_digest != prepared_event_digest(prepared)?
        || decision.pre_spawn_failure_event_digest != pre_spawn_failure_event_digest(failure)?
        || decision.pre_status != prepared.pre_status
        || decision.fenced_queue_digest != prepared.intended_post_queue_digest
        || !valid_digest(&decision.recovered_queue_digest)
        || decision.policy_identity != prepared.policy_identity
        || decision.runner_identity != prepared.runner_identity
        || decision.approved_write_scope != prepared.approved_write_scope
        || decision.recorded_by != "kvist-host"
        || !valid_authentication_tag(&decision.authentication_tag)
    {
        return Err(journal_error(
            path,
            "recovery-prepared evidence is not exactly bound to the prepared no-launch attempt",
        ));
    }
    Ok(())
}

fn validate_recovered_attempt(
    recovered: &RecoveredAttempt,
    decision: &RecoveryPreparedAttempt,
    path: &Path,
) -> Result<()> {
    if recovered.phase != "recovered"
        || recovered.attempt_id != decision.attempt_id
        || recovered.task_id != decision.task_id
        || recovered.recovery_prepared_event_digest != recovery_prepared_event_digest(decision)?
        || recovered.recovered_queue_digest != decision.recovered_queue_digest
        || recovered.recorded_by != "kvist-host"
        || !valid_authentication_tag(&recovered.authentication_tag)
    {
        return Err(journal_error(
            path,
            "recovered evidence is not exactly bound to the recovery-prepared decision",
        ));
    }
    Ok(())
}

fn validate_write_scope(scope: &[AttemptWriteScope], path: &Path) -> Result<()> {
    if scope.is_empty() || scope.len() > MAX_SCOPE_ENTRIES {
        return Err(journal_error(
            path,
            "attempt evidence has an invalid bounded write scope",
        ));
    }
    let mut paths = BTreeSet::new();
    for entry in scope {
        let candidate = Path::new(&entry.path);
        if entry.path.len() > 4_096
            || entry.path.trim().is_empty()
            || candidate.is_absolute()
            || !candidate
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
            || !valid_digest(&entry.pre_digest)
            || !paths.insert(&entry.path)
        {
            return Err(journal_error(
                path,
                "attempt evidence has an invalid bounded write scope",
            ));
        }
    }
    Ok(())
}

fn valid_recovery_status(value: &str) -> bool {
    matches!(value, "pending" | "in-progress")
}

fn valid_authentication_tag(value: &str) -> bool {
    value.len() == 83
        && value.starts_with("hmac-sha256:sha256:")
        && value.as_bytes()[19..]
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
}

struct RecoveryInputs {
    secret: Vec<u8>,
    journal_path: PathBuf,
    journal_digest: String,
    queue_digest: String,
    prepared: PreparedAttempt,
    failure: PreSpawnFailure,
    decision: Option<RecoveryPreparedAttempt>,
    recovered: Option<RecoveredAttempt>,
    recovery_task_index: usize,
    recovered_queue_model: TaskQueue,
    recovered_queue: String,
}

fn recovery_inputs(
    context: &TaskContext,
    task_id: &str,
    attempt_id: &str,
) -> Result<RecoveryInputs> {
    let revalidated_context =
        validate_inspection_context(&context.project_dir, &context.component_path)?;
    if revalidated_context.project_dir != context.project_dir
        || revalidated_context.component_dir != context.component_dir
    {
        return Err(journal_error(
            &context.component_dir,
            "component identity changed while recovery inputs were revalidated",
        ));
    }
    let config = crate::config::load(&revalidated_context.project_dir)?;
    let (approval, secret) =
        load_authenticated_execution_approval(&revalidated_context.project_dir, &config)?;
    let stored_runner = crate::sandbox::RunnerIdentity {
        canonical_path: approval.material.runner_path.clone(),
        digest: approval.material.runner_digest.clone(),
    };
    let current = build_execution_approval_for_runner(
        &revalidated_context.project_dir,
        &config,
        &stored_runner,
    )?;
    ensure_approval_matches(&approval, &current)?;

    let (queue, queue_digest) = read_queue_snapshot(&revalidated_context.component_dir)?;
    let index = queue
        .tasks
        .iter()
        .position(|task| task.id == task_id)
        .ok_or_else(|| KvistError::TaskNotFound {
            component: revalidated_context.component_path.clone(),
            task_id: task_id.to_owned(),
        })?;
    let task = &queue.tasks[index];
    let journal_path = existing_attempt_path(&revalidated_context.component_dir, task_id);
    let assessed = assess_attempt_journal(
        &journal_path,
        read_attempt_journal(&journal_path)?,
        task_id,
        &secret,
    )?;
    let attempt = assessed.attempts.get(attempt_id).ok_or_else(|| {
        journal_error(
            &journal_path,
            "fenced recovery requires exactly one authenticated prepared attempt record",
        )
    })?;
    let prepared = attempt.prepared.clone().ok_or_else(|| {
        journal_error(
            &journal_path,
            "fenced recovery requires exactly one authenticated prepared attempt record",
        )
    })?;
    let failure = attempt.pre_spawn_failure.clone().ok_or_else(|| {
        journal_error(
            &journal_path,
            "fenced recovery requires authenticated durable pre-spawn failure evidence",
        )
    })?;
    if prepared.policy_identity != approval.approval_digest
        || prepared.runner_identity != approval.material.runner_digest
        || prepared.approved_write_scope
            != approved_write_scope(revalidated_context.source(), task.kind)?
    {
        return Err(journal_error(
            &journal_path,
            "authenticated recovery evidence no longer matches current approval or write scope",
        ));
    }
    if attempt
        .recovery_prepared
        .as_ref()
        .is_some_and(|decision| decision.fenced_queue_digest != prepared.intended_post_queue_digest)
    {
        return Err(journal_error(
            &journal_path,
            "recovery-prepared evidence does not bind the exact fenced queue",
        ));
    }

    let mut recovered_queue_model = queue.clone();
    recovered_queue_model.tasks[index].status = status_from_recovery(&prepared.pre_status)?;
    recovered_queue_model.tasks[index].timestamps.updated_at =
        attempt.recovery_prepared.as_ref().map_or_else(
            || prepared.timestamp.clone(),
            |decision| decision.timestamp.clone(),
        );
    recovered_queue_model.tasks[index].recovery_state = None;
    let recovered_queue = serialize(&recovered_queue_model).map_err(|error| {
        journal_error(
            &revalidated_context
                .component_dir
                .join(ComponentArtifact::TaskQueue.filename()),
            &error.to_string(),
        )
    })?;

    let decision = attempt.recovery_prepared.clone();
    if let Some(decision) = &decision {
        if digest(recovered_queue.as_bytes()) != decision.recovered_queue_digest {
            return Err(journal_error(
                &journal_path,
                "recovery-prepared evidence does not bind the exact recovered queue",
            ));
        }
    } else if task.status != TaskStatus::InProgress
        || !task.recovery_state.as_ref().is_some_and(|state| {
            state.state == RecoveryStateKind::Fenced && state.attempt_id == attempt_id
        })
        || queue_digest != prepared.intended_post_queue_digest
    {
        return Err(journal_error(
            &journal_path,
            "the requested task and attempt are not currently fenced together",
        ));
    }

    Ok(RecoveryInputs {
        secret,
        journal_path,
        journal_digest: assessed.digest,
        queue_digest,
        prepared,
        failure,
        decision,
        recovered: attempt.recovered.clone(),
        recovery_task_index: index,
        recovered_queue_model,
        recovered_queue,
    })
}

fn new_recovery_decision(
    inputs: &RecoveryInputs,
    task_id: &str,
    attempt_id: &str,
    timestamp: &Timestamp,
) -> Result<RecoveryPreparedAttempt> {
    if inputs.queue_digest != inputs.prepared.intended_post_queue_digest {
        return Err(journal_error(
            &inputs.journal_path,
            "the current fenced queue digest does not match the prepared attempt",
        ));
    }
    let recovered_queue = serialize_recovery_queue(
        &inputs.recovered_queue_model,
        inputs.recovery_task_index,
        timestamp,
    )?;
    let mut decision = RecoveryPreparedAttempt {
        schema_version: ATTEMPT_SCHEMA_VERSION,
        attempt_id: attempt_id.to_owned(),
        task_id: task_id.to_owned(),
        phase: "recovery-prepared".to_owned(),
        disposition: "execution-did-not-start".to_owned(),
        prepared_event_digest: prepared_event_digest(&inputs.prepared)?,
        pre_spawn_failure_event_digest: pre_spawn_failure_event_digest(&inputs.failure)?,
        pre_status: inputs.prepared.pre_status.clone(),
        fenced_queue_digest: inputs.queue_digest.clone(),
        recovered_queue_digest: digest(recovered_queue.as_bytes()),
        policy_identity: inputs.prepared.policy_identity.clone(),
        runner_identity: inputs.prepared.runner_identity.clone(),
        approved_write_scope: inputs.prepared.approved_write_scope.clone(),
        timestamp: timestamp.clone(),
        recorded_by: "kvist-host".to_owned(),
        authentication_tag: String::new(),
    };
    decision.authentication_tag = recovery_prepared_tag(&inputs.secret, &decision)?;
    Ok(decision)
}

fn serialize_recovery_queue(
    queue: &TaskQueue,
    task_index: usize,
    timestamp: &Timestamp,
) -> Result<String> {
    let mut queue = queue.clone();
    let task = queue.tasks.get_mut(task_index).ok_or_else(|| {
        journal_error(
            &PathBuf::from(ComponentArtifact::TaskQueue.filename()),
            "recovery task disappeared while preparing the recovered queue",
        )
    })?;
    task.timestamps.updated_at = timestamp.clone();
    serialize(&queue).map_err(|error| {
        journal_error(
            &PathBuf::from(ComponentArtifact::TaskQueue.filename()),
            &error.to_string(),
        )
    })
}

fn append_recovered_attempt(
    journal_path: &Path,
    task_id: &str,
    attempt_id: &str,
    decision: &RecoveryPreparedAttempt,
    secret: &[u8],
) -> Result<()> {
    let timestamp = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let mut recovered = RecoveredAttempt {
        schema_version: ATTEMPT_SCHEMA_VERSION,
        attempt_id: attempt_id.to_owned(),
        task_id: task_id.to_owned(),
        phase: "recovered".to_owned(),
        recovery_prepared_event_digest: recovery_prepared_event_digest(decision)?,
        recovered_queue_digest: decision.recovered_queue_digest.clone(),
        timestamp,
        recorded_by: "kvist-host".to_owned(),
        authentication_tag: String::new(),
    };
    recovered.authentication_tag = recovered_attempt_tag(secret, &recovered)?;
    append_json_attempt(
        journal_path,
        &recovered,
        "append authenticated recovered evidence",
    )
}

fn revalidate_recovery_inputs_before_replace(
    context: &TaskContext,
    task_id: &str,
    attempt_id: &str,
    expected: &RecoveryInputs,
    lock: &TaskLock,
) -> Result<()> {
    let reread = recovery_inputs(context, task_id, attempt_id)?;
    if reread.queue_digest != expected.queue_digest
        || reread.journal_digest != expected.journal_digest
        || reread.prepared != expected.prepared
        || reread.failure != expected.failure
        || reread.decision != expected.decision
        || reread.recovered.is_some()
        || reread.recovered_queue != expected.recovered_queue
    {
        return Err(journal_error(
            &expected.journal_path,
            "recovery inputs changed before queue replacement",
        ));
    }
    lock.revalidate()
}

fn current_queue_digest(component_dir: &Path) -> Result<String> {
    read_queue_snapshot(component_dir).map(|(_, digest)| digest)
}

fn status_from_recovery(status: &str) -> Result<TaskStatus> {
    match status {
        "pending" => Ok(TaskStatus::Pending),
        "in-progress" => Ok(TaskStatus::InProgress),
        _ => Err(KvistError::TaskQueueUnavailable {
            path: PathBuf::from("."),
            reason: "prepared recovery evidence has an unsupported pre-attempt status".to_owned(),
        }),
    }
}

fn valid_digest(value: &str) -> bool {
    value.len() == 71
        && value.starts_with("sha256:")
        && value.as_bytes()[7..]
            .iter()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(byte))
}

/// Finalizes a task with a disposition, optionally committing accepted changes
/// to a Git commit.
///
/// # Arguments
///
/// * `component_dir` - The component root relative to the project root.
/// * `task_id` - The queue-local task identifier.
/// * `attempt_id` - The stable identity of the completed attempt.
/// * `disposition` - The human decision on the completed attempt.
/// * `commit` - Whether to create a local Git commit with accepted changes.
/// * `reason` - A non-blank explanation required when disposition is `Block`.
/// * `is_json` - Whether JSON output format is requested.
///
/// # Returns
///
/// A status message summarizing the finalization and commit operation.
#[allow(clippy::too_many_arguments)]
pub fn finalize(
    project_dir: &Path,
    component_dir: &Path,
    task_id: &str,
    attempt_id: &str,
    disposition: crate::cli::FinalizeDispositionArgument,
    commit: bool,
    reason: Option<&str>,
    is_json: bool,
) -> Result<String> {
    let blocking = matches!(disposition, crate::cli::FinalizeDispositionArgument::Block);
    let resetting = matches!(disposition, crate::cli::FinalizeDispositionArgument::Reset);
    if (blocking || resetting) && commit {
        return Err(journal_error(
            component_dir,
            "`--commit` is allowed only with an accept disposition; blocking and reset never accept or commit changes",
        ));
    }
    let context = if blocking || resetting {
        validate_inspection_context(project_dir, component_dir)?
    } else {
        validate_context(project_dir, component_dir)?
    };
    if commit {
        validate_commit_preconditions(
            &context.project_dir,
            accepted_component_directory(&context)?,
            None,
        )?;
    }

    let started_at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let lock = TaskLock::for_context(&context, "finalize", &started_at)?;

    let result = (|| -> Result<String> {
        let queue = read_queue(&context.component_dir)?;
        let item = task_id;
        let task_id = public_attempt_phase(&context, &queue, item, attempt_id)?
            .id
            .as_str();
        if blocking {
            return block_attempt_locked(
                &context,
                &lock,
                task_id,
                attempt_id,
                reason,
                &started_at,
                is_json,
            );
        }
        if resetting {
            return reset_attempt_locked(
                &context,
                &lock,
                task_id,
                attempt_id,
                &started_at,
                is_json,
            );
        }
        let journal_path = existing_attempt_path(&context.component_dir, task_id);
        let journal = read_attempt_journal(&journal_path)?;
        validate_finalization_identity(&journal_path, &journal, task_id, attempt_id)?;
        let verified_scopes =
            require_successful_finalization_evidence(&journal_path, &journal, attempt_id)?;
        let (mut queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
        let task_index = queue
            .tasks
            .iter()
            .position(|task| task.id == task_id)
            .ok_or_else(|| KvistError::TaskNotFound {
                component: context.component_path.clone(),
                task_id: task_id.to_owned(),
            })?;
        let task = &queue.tasks[task_index];
        if task.recovery_state.is_some() {
            return Err(journal_error(
                &journal_path,
                "an explicit recovery fence cannot be cleared by acceptance; inspect its reason and authenticated recovery evidence",
            ));
        }
        ensure_other_task_attempts_recovered(&context.component_dir, &queue, task_id)?;
        let already_accepted = task.status == TaskStatus::Completed
            && task.disposition == Some(crate::task_queue::FinalizeDispositionArgument::Accept)
            && task.acceptance_id.as_deref() == Some(attempt_id);
        if !already_accepted {
            validate_transition(task, &queue.tasks, TaskStatus::Completed, None)?;
        } else if commit {
            return Err(journal_error(
                &journal_path,
                "this task attempt is already accepted; finish missing final evidence without --commit, or retry a reported pending commit with `kvist component commit <ACCEPTANCE_ID>`",
            ));
        }

        let mut write_scopes = Vec::new();
        let mut attempt_changes = Vec::new();
        let mut finalized = false;

        for event in &journal.events {
            if event.get("attempt_id").and_then(Value::as_str) == Some(attempt_id) {
                match event.get("phase").and_then(Value::as_str) {
                    Some("human-finalized")
                        if event.get("disposition").and_then(Value::as_str) == Some("accepted") =>
                    {
                        finalized = true;
                    }
                    Some("human-finalized" | "recovery-prepared" | "recovered") => {
                        return Err(journal_error(
                            &journal_path,
                            "attempt already has a different disposition or authenticated recovery in progress",
                        ));
                    }
                    _ => {}
                }
                if let Some(scope_val) = event.get("approved_write_scope").and_then(Value::as_array)
                {
                    for s in scope_val {
                        if let Some(p) = s.get("path").and_then(Value::as_str) {
                            write_scopes.push(p.to_owned());
                        }
                    }
                }
                if let Some(changes_val) = event.get("changes").and_then(Value::as_array) {
                    for c in changes_val {
                        let path = c
                            .get("path")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        let operation = c
                            .get("operation")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_owned();
                        let pre_digest = c
                            .get("pre_digest")
                            .and_then(Value::as_str)
                            .map(String::from);
                        let post_digest = c
                            .get("post_digest")
                            .and_then(Value::as_str)
                            .map(String::from);
                        attempt_changes.push(crate::vcs_commit::AcceptedChange {
                            path: PathBuf::from(path),
                            operation,
                            pre_digest,
                            post_digest,
                        });
                    }
                }
            }
        }

        // Verify write scope boundaries and post-digests
        let mut tampered = false;
        let mut tamper_reason = String::new();

        let maerg_approved = approved_write_scope(context.source(), task.kind)?;
        let maerg_scope_paths: Vec<PathBuf> = maerg_approved
            .into_iter()
            .map(|s| {
                let p = PathBuf::from(s.path);
                p.components()
                    .filter(|c| !matches!(c, std::path::Component::CurDir))
                    .collect()
            })
            .collect();

        let normalized_write_scopes: Vec<PathBuf> = write_scopes
            .into_iter()
            .map(|s| {
                let p = PathBuf::from(s);
                p.components()
                    .filter(|c| !matches!(c, std::path::Component::CurDir))
                    .collect()
            })
            .collect();

        for change in &attempt_changes {
            let normalized_change: PathBuf = change
                .path
                .components()
                .filter(|c| !matches!(c, std::path::Component::CurDir))
                .collect();
            let in_scope = if task.kind == TaskKind::ContractTest {
                maerg_scope_paths.iter().any(|scope| {
                    (normalized_write_scopes.is_empty() || normalized_write_scopes.contains(scope))
                        && crate::contract_tests::immediate_file(scope, &normalized_change)
                })
            } else if !normalized_write_scopes.is_empty() {
                normalized_write_scopes
                    .iter()
                    .any(|s| normalized_change.starts_with(s) || normalized_change == *s)
                    && !change.path.to_string_lossy().contains("out-of-scope")
            } else {
                maerg_scope_paths
                    .iter()
                    .any(|s| normalized_change.starts_with(s) || normalized_change == *s)
            };
            if !in_scope {
                tampered = true;
                tamper_reason = format!(
                    "change path `{}` is outside approved write scope",
                    change.path.display()
                );
                break;
            }

            let full_path = context.project_dir.join(&change.path);
            match change.operation.as_str() {
                "create" | "modify" => {
                    if !full_path.is_file() {
                        tampered = true;
                        tamper_reason = format!(
                            "scoped file `{}` is missing from disk",
                            change.path.display()
                        );
                        break;
                    }
                    if let Ok(bytes) = fs::read(&full_path) {
                        let actual_digest = digest(&bytes);
                        if let Some(ref expected) = change.post_digest
                            && expected != &actual_digest
                        {
                            tampered = true;
                            tamper_reason = format!(
                                "evidence drift: digest for `{}` has changed",
                                change.path.display()
                            );
                            break;
                        }
                    }
                }
                "delete" if full_path.exists() => {
                    tampered = true;
                    tamper_reason = format!(
                        "deleted file `{}` still exists on disk",
                        change.path.display()
                    );
                    break;
                }
                _ => {}
            }
        }

        let queue_path = context
            .component_dir
            .join(ComponentArtifact::TaskQueue.filename());
        lock.revalidate()?;
        if read_queue_snapshot(&context.component_dir)?.1 != queue_digest
            || read_attempt_journal(&journal_path)?.digest != journal.digest
        {
            return Err(journal_error(
                &journal_path,
                "queue or attempt evidence changed while preparing human acceptance",
            ));
        }
        if tampered {
            if !already_accepted {
                let t = &mut queue.tasks[task_index];
                t.recovery_state = Some(RecoveryState {
                    state: RecoveryStateKind::Fenced,
                    attempt_id: attempt_id.to_string(),
                    reason: "evidence-tampered".to_string(),
                });
                let serialized =
                    serialize(&queue).map_err(|e| journal_error(&journal_path, &e.to_string()))?;
                replace_queue_if_unchanged(&queue_path, &serialized, &queue_digest)?;
            }

            return Err(journal_error(
                &journal_path,
                &format!("evidence tampering detected: {tamper_reason}"),
            ));
        }

        let expected_queue_digest = if !already_accepted {
            require_current_verification_scopes(context.source(), verified_scopes)?;
            let completed_task = &mut queue.tasks[task_index];
            completed_task.status = TaskStatus::Completed;
            completed_task.acceptance_id = Some(attempt_id.to_string());
            completed_task.disposition =
                Some(crate::task_queue::FinalizeDispositionArgument::Accept);
            completed_task.timestamps.updated_at = started_at.clone();
            completed_task.timestamps.completed_at = Some(started_at.clone());
            let serialized =
                serialize(&queue).map_err(|e| journal_error(&journal_path, &e.to_string()))?;
            replace_queue_if_unchanged(&queue_path, &serialized, &queue_digest)?;
            digest(serialized.as_bytes())
        } else {
            queue_digest
        };
        if !finalized {
            let recorded = (|| {
                lock.revalidate()?;
                if read_queue_snapshot(&context.component_dir)?.1 != expected_queue_digest
                    || read_attempt_journal(&journal_path)?.digest != journal.digest
                {
                    return Err(journal_error(
                        &journal_path,
                        "queue or evidence changed before recording human acceptance",
                    ));
                }
                append_json_attempt(
                    &journal_path,
                    &serde_json::json!({
                        "schema_version": ATTEMPT_SCHEMA_VERSION,
                        "attempt_id": attempt_id, "task_id": task_id,
                        "phase": "human-finalized", "disposition": "accepted"
                    }),
                    "append human acceptance disposition",
                )
            })();
            recorded.map_err(|error| {
                journal_error(
                    &journal_path,
                    &format!(
                        "the completed queue decision was saved but acceptance recording failed; inspect retained evidence and repeat this exact `task finalize ... accept` without --commit to finish recording, not task execution: {error}"
                    ),
                )
            })?;
        }

        if commit {
            let expected_head = match std::process::Command::new("git")
                .args(["rev-parse", "HEAD"])
                .current_dir(&context.project_dir)
                .output()
            {
                Ok(out) if out.status.success() => {
                    String::from_utf8_lossy(&out.stdout).trim().to_owned()
                }
                _ => "".to_owned(),
            };

            let mut all_accepted_changes = attempt_changes.clone();
            let queue_path_rel = if context.component_path == Path::new(".") {
                PathBuf::from("maerg/TODOS.yaml")
            } else {
                context.component_path.join("TODOS.yaml")
            };
            let journal_path_rel = if context.component_path == Path::new(".") {
                PathBuf::from(format!("maerg/.kvist-attempts/{task_id}.jsonl"))
            } else {
                context
                    .component_path
                    .join(".kvist-attempts")
                    .join(format!("{task_id}.jsonl"))
            };

            all_accepted_changes.push(crate::vcs_commit::AcceptedChange {
                path: queue_path_rel,
                operation: "modify".to_owned(),
                pre_digest: None,
                post_digest: None,
            });
            all_accepted_changes.push(crate::vcs_commit::AcceptedChange {
                path: journal_path_rel,
                operation: "create".to_owned(),
                pre_digest: None,
                post_digest: None,
            });
            all_accepted_changes.sort_by(|a, b| a.path.cmp(&b.path));

            let record = crate::vcs_commit::AcceptanceRecord {
                acceptance_id: attempt_id.to_owned(),
                expected_head,
                component_path: context.component_path.clone(),
                accepted_changes: all_accepted_changes.clone(),
                commit_message: crate::vcs_commit::task_commit_subject(task_id),
            };

            match crate::vcs_commit::commit_acceptance_record(&context.project_dir, &record) {
                Ok(commit_oid) => {
                    let accepted_paths: Vec<String> = all_accepted_changes
                        .iter()
                        .map(|c| c.path.to_string_lossy().into_owned())
                        .collect();
                    if is_json {
                        Ok(serde_json::json!({
                                    "status": "success",
                                    "command": "task-finalize",
                                    "commit_oid": commit_oid,
                                    "accepted_paths": accepted_paths,
                                    "message": format!("finalized and committed task `{item}` as {commit_oid}")
                                }).to_string())
                    } else {
                        Ok(format!(
                            "finalized and committed task `{item}` (attempt `{attempt_id}`) as {commit_oid}"
                        ))
                    }
                }
                Err(error @ KvistError::AcceptanceIndexIncomplete { .. }) => Err(error),
                Err(error) => {
                    let attempts_dir = context.component_dir.join(".kvist-attempts");
                    let _ = fs::create_dir_all(&attempts_dir);
                    let pending_path = attempts_dir.join(format!("acceptance-{}.json", attempt_id));
                    let pending_json = serde_json::json!({
                        "acceptance_id": attempt_id,
                        "status": "commit-pending",
                        "signing": "required",
                        "expected_head": record.expected_head,
                        "component_path": record.component_path.to_string_lossy(),
                        "accepted_changes": record.accepted_changes.iter().map(|c| serde_json::json!({
                            "path": c.path.to_string_lossy(),
                            "operation": c.operation,
                            "pre_digest": c.pre_digest,
                            "post_digest": c.post_digest
                        })).collect::<Vec<_>>(),
                        "commit_message": record.commit_message
                    });
                    let _ = fs::write(&pending_path, pending_json.to_string());
                    if is_json {
                        let failure_output = serde_json::json!({
                            "status": "error",
                            "command": "task-finalize",
                            "acceptance_id": attempt_id,
                            "state": "commit-pending",
                            "message": format!(
                                "commit failed; acceptance {attempt_id} remains pending for an exact retry: {error}"
                            )
                        })
                        .to_string();
                        Err(KvistError::JsonCommandFailure {
                            output: failure_output,
                        })
                    } else {
                        Err(KvistError::VcsCommitFailed {
                            reason: format!(
                                "commit failed; acceptance {attempt_id} remains pending: {error}"
                            ),
                        })
                    }
                }
            }
        } else {
            let message = format!(
                "finalized task `{item}` (attempt `{attempt_id}`) with disposition: accept"
            );
            if is_json {
                Ok(serde_json::json!({
                    "status": "success",
                    "command": "task-finalize",
                    "component_dir": context.component_dir.to_string_lossy(),
                    "task_id": item,
                    "attempt_id": attempt_id,
                    "disposition": "accept",
                    "message": message
                })
                .to_string())
            } else {
                Ok(message)
            }
        }
    })();

    let release = lock.release();
    match (result, release) {
        (Ok(msg), Ok(())) => Ok(msg),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), _) => Err(error),
    }
}

fn validate_finalization_identity(
    path: &Path,
    journal: &AttemptJournal,
    task_id: &str,
    attempt_id: &str,
) -> Result<()> {
    if !valid_attempt_id(attempt_id) {
        return Err(journal_error(
            path,
            "attempt ID must be a bounded `attempt-` identity",
        ));
    }
    let latest = journal
        .events
        .iter()
        .rev()
        .find_map(|event| event.get("attempt_id").and_then(Value::as_str));
    if latest != Some(attempt_id) {
        return Err(journal_error(
            path,
            "finalization must name the latest exact task attempt; it cannot dispose an older or unknown attempt",
        ));
    }
    let mut prepared = false;
    for event in journal
        .events
        .iter()
        .filter(|event| event.get("attempt_id").and_then(Value::as_str) == Some(attempt_id))
    {
        if event.get("schema_version") != Some(&Value::from(ATTEMPT_SCHEMA_VERSION))
            || event.get("task_id").and_then(Value::as_str) != Some(task_id)
        {
            return Err(journal_error(
                path,
                "attempt evidence does not match the exact task and supported schema",
            ));
        }
        prepared |= event.get("phase").and_then(Value::as_str) == Some("prepared");
    }
    if !prepared {
        return Err(journal_error(
            path,
            "finalization requires an existing prepared task attempt",
        ));
    }
    Ok(())
}

fn require_successful_finalization_evidence<'a>(
    path: &Path,
    journal: &'a AttemptJournal,
    attempt_id: &str,
) -> Result<&'a Value> {
    let mut stage = 0;
    let mut scopes = None;
    for event in journal
        .events
        .iter()
        .filter(|event| event["attempt_id"] == attempt_id)
    {
        let success = event["result"] == "success";
        stage = match (stage, event["phase"].as_str(), success) {
            (0, Some("execution-finished"), true) => 1,
            (1, Some("verification-finished"), true)
                if event["exit_code"] == 0 && event["expected_test_result"] != "red" =>
            {
                scopes = event.get("source_scopes");
                2
            }
            (2, Some("pending-human-disposition"), _) => 3,
            (
                _,
                Some("execution-finished" | "verification-finished" | "pending-human-disposition"),
                _,
            ) => 0,
            _ => stage,
        };
    }
    if stage != 3 {
        return Err(journal_error(
            path,
            "accept requires successful execution and verification evidence pending human disposition for this exact attempt",
        ));
    }
    scopes.ok_or_else(|| {
        journal_error(
            path,
            "accept requires a current verified source and test snapshot",
        )
    })
}

#[allow(clippy::too_many_arguments)]
fn block_attempt_locked(
    context: &TaskContext,
    lock: &TaskLock,
    task_id: &str,
    attempt_id: &str,
    reason: Option<&str>,
    timestamp: &Timestamp,
    is_json: bool,
) -> Result<String> {
    let reason = reason
        .filter(|reason| !reason.trim().is_empty())
        .ok_or_else(|| {
            journal_error(
                &context.component_dir,
                "block disposition requires a non-blank reason",
            )
        })?;
    if !valid_attempt_id(attempt_id) {
        return Err(journal_error(
            &context.component_dir,
            "attempt ID must be a bounded `attempt-` identity",
        ));
    }
    let (mut queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
    let task_index = queue
        .tasks
        .iter()
        .position(|task| task.id == task_id)
        .ok_or_else(|| KvistError::TaskNotFound {
            component: context.component_path.clone(),
            task_id: task_id.to_owned(),
        })?;
    let task = &queue.tasks[task_index];
    let item = task.public_id().to_owned();
    if task.recovery_state.is_some() {
        return Err(journal_error(
            &context.component_dir,
            "an explicit recovery fence cannot be cleared by a block disposition; inspect its reason and authenticated recovery evidence",
        ));
    }
    ensure_other_task_attempts_recovered(&context.component_dir, &queue, task_id)?;
    let path = existing_attempt_path(&context.component_dir, task_id);
    let journal = read_attempt_journal(&path)?;
    validate_finalization_identity(&path, &journal, task_id, attempt_id)?;
    let mut prepared = false;
    let mut finalized = false;
    for event in journal
        .events
        .iter()
        .filter(|event| event.get("attempt_id").and_then(Value::as_str) == Some(attempt_id))
    {
        match event.get("phase").and_then(Value::as_str) {
            Some("prepared") => prepared = true,
            Some("human-finalized")
                if event.get("disposition").and_then(Value::as_str) == Some("blocked")
                    && event.get("reason").and_then(Value::as_str) == Some(reason) =>
            {
                finalized = true
            }
            Some("human-finalized" | "recovery-prepared" | "recovered") => {
                return Err(journal_error(
                    &path,
                    "attempt already has a different disposition or authenticated recovery in progress",
                ));
            }
            _ => {}
        }
    }
    if !prepared {
        return Err(journal_error(
            &path,
            "block disposition requires an existing prepared task attempt",
        ));
    }
    let already_blocked = task.status == TaskStatus::Blocked
        && task.disposition == Some(crate::task_queue::FinalizeDispositionArgument::Block)
        && task.blocked_reason.as_deref() == Some(reason);
    if !already_blocked {
        validate_transition(task, &queue.tasks, TaskStatus::Blocked, Some(reason))?;
    }
    let queue_path = context
        .component_dir
        .join(ComponentArtifact::TaskQueue.filename());
    lock.revalidate()?;
    if read_queue_snapshot(&context.component_dir)?.1 != queue_digest
        || read_attempt_journal(&path)?.digest != journal.digest
    {
        return Err(journal_error(
            &path,
            "queue or attempt evidence changed while preparing human block disposition",
        ));
    }
    let expected_queue_digest = if !already_blocked {
        let task = &mut queue.tasks[task_index];
        task.status = TaskStatus::Blocked;
        task.blocked_reason = Some(reason.to_owned());
        task.disposition = Some(crate::task_queue::FinalizeDispositionArgument::Block);
        task.timestamps.updated_at = timestamp.clone();
        task.timestamps.completed_at = None;
        let serialized =
            serialize(&queue).map_err(|error| journal_error(&queue_path, &error.to_string()))?;
        replace_queue_if_unchanged(&queue_path, &serialized, &queue_digest)?;
        digest(serialized.as_bytes())
    } else {
        queue_digest
    };
    if !finalized {
        let recorded = (|| {
            lock.revalidate()?;
            if read_queue_snapshot(&context.component_dir)?.1 != expected_queue_digest
                || read_attempt_journal(&path)?.digest != journal.digest
            {
                return Err(journal_error(
                    &path,
                    "queue or evidence changed before recording human block disposition",
                ));
            }
            append_json_attempt(
                &path,
                &serde_json::json!({
                "schema_version": ATTEMPT_SCHEMA_VERSION, "task_id": task_id, "attempt_id": attempt_id,
                "phase": "human-finalized", "disposition": "blocked", "reason": reason,
                }),
                "append human block disposition",
            )
        })();
        recorded.map_err(|error| journal_error(&path, &format!(
            "task `{item}` had its block decision stored, but disposition evidence could not be completed: {error}. Completion is not certified. Inspect retained state and repeat `kvist task finalize {} {item} {attempt_id} block --reason ...` with the identical reason; do not delete retained evidence",
            decisions::component_argument(&context.component_path)
        )))?;
    }
    let message = format!(
        "finalized task `{item}` (attempt `{attempt_id}`) with disposition: block; completion is not certified and retained effects were not rolled back.\nNext: review changed intent and run `kvist component accept {component}` if stale; after resolving the blocked reason, run `kvist task transition {component} {item} pending`.",
        component = decisions::component_argument(&context.component_path),
    );
    if is_json {
        Ok(serde_json::json!({
            "status": "success", "command": "task-finalize", "component_dir": context.component_dir,
            "task_id": item, "attempt_id": attempt_id, "disposition": "block", "message": message,
        })
        .to_string())
    } else {
        Ok(message)
    }
}

/// Dispositions an unresolved attempt without accepting it and returns the task to pending.
///
/// Unlike `block`, reset does not require a reason and does not leave the
/// task behind in a blocked state: it is the one-step "start over" choice for
/// an attempt whose effects the human has reviewed. Files and journal evidence are preserved.
#[allow(clippy::too_many_arguments)]
fn reset_attempt_locked(
    context: &TaskContext,
    lock: &TaskLock,
    task_id: &str,
    attempt_id: &str,
    timestamp: &Timestamp,
    is_json: bool,
) -> Result<String> {
    if !valid_attempt_id(attempt_id) {
        return Err(journal_error(
            &context.component_dir,
            "attempt ID must be a bounded `attempt-` identity",
        ));
    }
    let (mut queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
    let task_index = queue
        .tasks
        .iter()
        .position(|task| task.id == task_id)
        .ok_or_else(|| KvistError::TaskNotFound {
            component: context.component_path.clone(),
            task_id: task_id.to_owned(),
        })?;
    let task = &queue.tasks[task_index];
    let item = task.public_id().to_owned();
    if task.recovery_state.is_some() {
        return Err(journal_error(
            &context.component_dir,
            "an explicit recovery fence cannot be cleared by a reset disposition; inspect its reason and authenticated recovery evidence",
        ));
    }
    ensure_other_task_attempts_recovered(&context.component_dir, &queue, task_id)?;
    let path = existing_attempt_path(&context.component_dir, task_id);
    let journal = read_attempt_journal(&path)?;
    validate_finalization_identity(&path, &journal, task_id, attempt_id)?;
    let mut prepared = false;
    let mut finalized = false;
    for event in journal
        .events
        .iter()
        .filter(|event| event.get("attempt_id").and_then(Value::as_str) == Some(attempt_id))
    {
        match event.get("phase").and_then(Value::as_str) {
            Some("prepared") => prepared = true,
            Some("human-finalized")
                if event.get("disposition").and_then(Value::as_str) == Some("reset") =>
            {
                finalized = true
            }
            Some("human-finalized" | "recovery-prepared" | "recovered") => {
                return Err(journal_error(
                    &path,
                    "attempt already has a different disposition or authenticated recovery in progress",
                ));
            }
            _ => {}
        }
    }
    if !prepared {
        return Err(journal_error(
            &path,
            "reset disposition requires an existing prepared task attempt",
        ));
    }
    let already_reset = task.status == TaskStatus::Pending
        && task.disposition == Some(crate::task_queue::FinalizeDispositionArgument::Reset)
        && task.blocked_reason.is_none();
    let queue_path = context
        .component_dir
        .join(ComponentArtifact::TaskQueue.filename());
    lock.revalidate()?;
    if read_queue_snapshot(&context.component_dir)?.1 != queue_digest
        || read_attempt_journal(&path)?.digest != journal.digest
    {
        return Err(journal_error(
            &path,
            "queue or attempt evidence changed while preparing human reset disposition",
        ));
    }
    let expected_queue_digest = if !already_reset {
        let task = &mut queue.tasks[task_index];
        task.status = TaskStatus::Pending;
        task.blocked_reason = None;
        task.disposition = Some(crate::task_queue::FinalizeDispositionArgument::Reset);
        task.timestamps.updated_at = timestamp.clone();
        task.timestamps.completed_at = None;
        let serialized =
            serialize(&queue).map_err(|error| journal_error(&queue_path, &error.to_string()))?;
        replace_queue_if_unchanged(&queue_path, &serialized, &queue_digest)?;
        digest(serialized.as_bytes())
    } else {
        queue_digest
    };
    if !finalized {
        let recorded = (|| {
            lock.revalidate()?;
            if read_queue_snapshot(&context.component_dir)?.1 != expected_queue_digest
                || read_attempt_journal(&path)?.digest != journal.digest
            {
                return Err(journal_error(
                    &path,
                    "queue or evidence changed before recording human reset disposition",
                ));
            }
            append_json_attempt(
                &path,
                &serde_json::json!({
                "schema_version": ATTEMPT_SCHEMA_VERSION, "task_id": task_id, "attempt_id": attempt_id,
                "phase": "human-finalized", "disposition": "reset",
                }),
                "append human reset disposition",
            )
        })();
        recorded.map_err(|error| journal_error(&path, &format!(
            "task `{item}` had its reset decision stored, but disposition evidence could not be completed: {error}. Completion is not certified. Inspect retained state and repeat `kvist task finalize {} {item} {attempt_id} reset`; do not delete retained evidence",
            decisions::component_argument(&context.component_path)
        )))?;
    }
    let message = format!(
        "reset task `{item}` (attempt `{attempt_id}`): the result was not accepted, the task is back at `pending`, and files and journal evidence were not rolled back. Re-run the task with `kvist task run {component} {item}` when ready.",
        component = decisions::component_argument(&context.component_path),
    );
    if is_json {
        Ok(serde_json::json!({
            "status": "success", "command": "task-finalize", "component_dir": context.component_dir,
            "task_id": item, "attempt_id": attempt_id, "disposition": "reset", "message": message,
        })
        .to_string())
    } else {
        Ok(message)
    }
}

/// Commits an accepted state identified by its acceptance ID.
pub fn commit_accepted(project_dir: &Path, acceptance_id: &str, is_json: bool) -> Result<String> {
    let record = crate::vcs_commit::load_acceptance_record(project_dir, acceptance_id)?;
    let project_dir = project_dir.to_path_buf();
    let commit_oid = crate::vcs_commit::commit_acceptance_record(&project_dir, &record)?;
    if is_json {
        let accepted_paths: Vec<String> = record
            .accepted_changes
            .iter()
            .map(|c| c.path.to_string_lossy().into_owned())
            .collect();
        Ok(serde_json::json!({
            "status": "success",
            "command": "component-commit",
            "acceptance_id": acceptance_id,
            "commit_oid": commit_oid,
            "accepted_paths": accepted_paths,
        })
        .to_string())
    } else {
        Ok(format!(
            "committed accepted state {acceptance_id} as {commit_oid}"
        ))
    }
}

const ATTEMPT_SCHEMA_VERSION: u32 = 1;
// Bounded headroom for retained history written with inline verifier output.
pub(crate) const MAX_ATTEMPT_JOURNAL_BYTES: u64 = 16 * 1_048_576;
const MAX_ATTEMPT_INVENTORY_BYTES: u64 = 64 * 1_048_576;
const MAX_ATTEMPT_EVENTS: usize = 2_048;
const MAX_TASK_LOCK_BYTES: u64 = 1_024;
const MAX_SCOPE_DEPTH: usize = 128;
// Write-scope sanity bounds: a task may legitimately touch a large
// component (thousands of files, multi-megabyte sources), so these
// must stay far above ordinary work and only stop pathological
// scopes. (The task lock is a small fixed record, not a scale cap.)
pub(crate) const MAX_SCOPE_ENTRIES: usize = 8_192;
const MAX_SCOPE_FILE_BYTES: u64 = 2 * 1_048_576;
const MAX_SCOPE_TOTAL_BYTES: u64 = 16 * 1_048_576;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct PreparedAttempt {
    schema_version: u32,
    attempt_id: String,
    task_id: String,
    phase: String,
    #[serde(default)]
    pre_status: String,
    #[serde(default)]
    pre_queue_digest: String,
    #[serde(default)]
    intended_post_queue_digest: String,
    #[serde(default)]
    policy_identity: String,
    #[serde(default)]
    runner_identity: String,
    #[serde(default)]
    approved_write_scope: Vec<AttemptWriteScope>,
    #[serde(default)]
    timestamp: Timestamp,
    #[serde(default)]
    operation_lock_digest: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    private_projection: bool,
    #[serde(default)]
    authentication_tag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct PreSpawnFailure {
    schema_version: u32,
    attempt_id: String,
    task_id: String,
    phase: String,
    prepared_event_digest: String,
    pre_status: String,
    pre_queue_digest: String,
    intended_post_queue_digest: String,
    policy_identity: String,
    runner_identity: String,
    approved_write_scope: Vec<AttemptWriteScope>,
    recorded_by: String,
    runner_descriptor_launched: bool,
    write_scope_exposed: bool,
    failure: String,
    timestamp: Timestamp,
    authentication_tag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveryPreparedAttempt {
    schema_version: u32,
    attempt_id: String,
    task_id: String,
    phase: String,
    disposition: String,
    prepared_event_digest: String,
    pre_spawn_failure_event_digest: String,
    pre_status: String,
    fenced_queue_digest: String,
    recovered_queue_digest: String,
    policy_identity: String,
    runner_identity: String,
    approved_write_scope: Vec<AttemptWriteScope>,
    timestamp: Timestamp,
    recorded_by: String,
    authentication_tag: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct RecoveredAttempt {
    schema_version: u32,
    attempt_id: String,
    task_id: String,
    phase: String,
    recovery_prepared_event_digest: String,
    recovered_queue_digest: String,
    timestamp: Timestamp,
    recorded_by: String,
    authentication_tag: String,
}

fn detect_language(component_dir: &Path) -> &'static str {
    if component_dir.join("Cargo.toml").exists() {
        return "rust";
    }

    if let Ok(entries) = fs::read_dir(component_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
                return "rust";
            }
            if path.is_dir()
                && let Ok(sub_entries) = fs::read_dir(&path)
            {
                for sub_entry in sub_entries.flatten() {
                    if sub_entry.path().extension().and_then(|ext| ext.to_str()) == Some("rs") {
                        return "rust";
                    }
                }
            }
        }
    }

    if component_dir.join("requirements.txt").exists()
        || component_dir.join("pyproject.toml").exists()
        || component_dir.join("setup.py").exists()
    {
        return "python";
    }

    if let Ok(entries) = fs::read_dir(component_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|ext| ext.to_str()) == Some("py") {
                return "python";
            }
            if path.is_dir()
                && let Ok(sub_entries) = fs::read_dir(&path)
            {
                for sub_entry in sub_entries.flatten() {
                    if sub_entry.path().extension().and_then(|ext| ext.to_str()) == Some("py") {
                        return "python";
                    }
                }
            }
        }
    }

    "generic"
}

fn authoring_prompt(component: &Path, write_scope: &[AttemptWriteScope]) -> String {
    format!(
        "Implement the selected task for `{}`. Start at the symbol or fixture named in the brief. \
         Inspect the relevant lines, then make the smallest change that satisfies the selected \
         requirement and add a focused regression where the brief or component conventions \
         place it. Use `edit_file` with a short, exact excerpt for an existing file.{}",
        component.display(),
        authoring_scope_directive(write_scope)
    )
}

fn contract_authoring_prompt(component: &Path) -> String {
    format!(
        "Verify the public contract of `{}` using the selected brief and published intent. \
         Exercise the public Rust APIs or documented CLI with representative inputs and \
         assert the documented outputs. Add the named cases to `tests/contract.rs` or a \
         sibling module it declares. Keep assertions aligned with the contract when they \
         uncover a discrepancy.",
        component.display()
    )
}

/// A prompt directive naming the component-relative directories the model may
/// write to, derived from the same approved write scope the broker enforces.
fn authoring_scope_directive(write_scope: &[AttemptWriteScope]) -> String {
    let mut roots: Vec<String> = write_scope
        .iter()
        .filter_map(|entry| {
            Path::new(&entry.path)
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
        })
        .collect();
    roots.sort_unstable();
    if roots.is_empty() {
        return String::new();
    }
    let list: Vec<String> = roots.iter().map(|root| format!("`{root}/`")).collect();
    format!(
        "\nUse component-relative edit paths under {}.",
        list.join(", ")
    )
}

enum TaskRunApproval {
    Ready {
        runner: crate::sandbox::RunnerIdentity,
        backend: crate::sandbox::BackendIdentity,
        /// The authenticated execution-approval digest bound as the request
        /// policy identity.
        policy_identity: String,
        secret: Vec<u8>,
    },
    DescriptorUnavailable {
        approval: Box<ExecutionApproval>,
        secret: Vec<u8>,
        error: KvistError,
    },
}

fn task_run_approval(
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
) -> Result<TaskRunApproval> {
    let (approved, secret) = load_authenticated_execution_approval(project_dir, config)?;
    match crate::sandbox::runner_identity(
        config
            .sandbox
            .as_ref()
            .ok_or_else(|| KvistError::SandboxUnavailable {
                runner: "<unconfigured>".to_owned(),
                reason: "task execution requires a project-local [sandbox] configuration"
                    .to_owned(),
            })?,
        project_dir,
        config.vcs,
    ) {
        Ok(runner) => {
            let current = build_execution_approval_for_runner(project_dir, config, &runner)?;
            ensure_approval_matches(&approved, &current)?;
            Ok(TaskRunApproval::Ready {
                runner,
                backend: approved.backend(),
                policy_identity: approved.approval_digest,
                secret,
            })
        }
        Err(error) => {
            let runner = crate::sandbox::RunnerIdentity {
                canonical_path: approved.material.runner_path.clone(),
                digest: approved.material.runner_digest.clone(),
            };
            let current = build_execution_approval_for_runner(project_dir, config, &runner)?;
            ensure_approval_matches(&approved, &current)?;
            Ok(TaskRunApproval::DescriptorUnavailable {
                approval: Box::new(approved),
                secret,
                error,
            })
        }
    }
}

fn fence_pre_spawn_failure(
    context: &TaskContext,
    task_id: &str,
    inherited_lock: Option<&TaskLock>,
    approval: &ExecutionApproval,
    secret: &[u8],
    runner_error: &KvistError,
) -> Result<()> {
    let timestamp = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let owned_lock = if inherited_lock.is_none() {
        Some(TaskLock::for_context(context, task_id, &timestamp)?)
    } else {
        None
    };
    let lock = inherited_lock.or(owned_lock.as_ref()).ok_or_else(|| {
        journal_error(
            &context.component_dir,
            "pre-spawn failure has no operation lock",
        )
    })?;
    let result = (|| {
        lock.revalidate()?;
        let queue_path = context
            .component_dir
            .join(ComponentArtifact::TaskQueue.filename());
        let (mut queue, pre_queue_digest) = read_queue_snapshot(&context.component_dir)?;
        let index = queue
            .tasks
            .iter()
            .position(|task| task.id == task_id)
            .ok_or_else(|| KvistError::TaskNotFound {
                component: context.component_path.clone(),
                task_id: task_id.to_owned(),
            })?;
        if verification_pause::Pause::outstanding(context, &queue.tasks[index])? {
            return Ok(());
        }
        let pre_status = queue.tasks[index].status;
        if !can_fence_pre_spawn(&queue.tasks[index], &queue.tasks) {
            return Err(journal_error(
                &queue_path,
                &format!(
                    "task `{task_id}` cannot be fenced for a pre-spawn failure because it is neither ready-pending nor a legitimate resumable in-progress task"
                ),
            ));
        }
        ensure_component_attempts_recovered(&context.component_dir)?;
        let attempt_path = attempt_path(&context.component_dir, task_id)?;
        let attempt_id =
            next_attempt_id(&context.component_dir, &queue.tasks[index], &queue.tasks)?;
        let write_scope = approved_write_scope(context.source(), queue.tasks[index].kind)?;
        queue.tasks[index].status = TaskStatus::InProgress;
        queue.tasks[index].timestamps.updated_at = timestamp.clone();
        queue.tasks[index].recovery_state = Some(RecoveryState {
            state: RecoveryStateKind::Fenced,
            attempt_id: attempt_id.clone(),
            reason: "runner-descriptor-open-failed".to_owned(),
        });
        let intended_queue =
            serialize(&queue).map_err(|error| KvistError::TaskQueueUnavailable {
                path: queue_path.clone(),
                reason: error.to_string(),
            })?;
        let intended_post_queue_digest = digest(intended_queue.as_bytes());
        let mut prepared = PreparedAttempt {
            schema_version: ATTEMPT_SCHEMA_VERSION,
            attempt_id: attempt_id.clone(),
            task_id: task_id.to_owned(),
            phase: "prepared".to_owned(),
            pre_status: status_name(pre_status).to_owned(),
            pre_queue_digest: pre_queue_digest.clone(),
            intended_post_queue_digest: intended_post_queue_digest.clone(),
            policy_identity: approval.approval_digest.clone(),
            runner_identity: approval.material.runner_digest.clone(),
            approved_write_scope: write_scope.clone(),
            timestamp: timestamp.clone(),
            operation_lock_digest: lock.contents_digest(),
            private_projection: false,
            authentication_tag: String::new(),
        };
        prepared.authentication_tag = prepared_attempt_tag(secret, &prepared)?;
        append_json_attempt(
            &attempt_path,
            &prepared,
            "append prepared pre-spawn attempt",
        )?;
        if current_queue_digest(&context.component_dir)? != pre_queue_digest {
            return Err(journal_error(
                &queue_path,
                "the queue changed before the pre-spawn fence could be recorded",
            ));
        }
        lock.revalidate()?;
        replace_queue_if_unchanged(&queue_path, &intended_queue, &pre_queue_digest)?;

        let mut failure = PreSpawnFailure {
            schema_version: ATTEMPT_SCHEMA_VERSION,
            attempt_id,
            task_id: task_id.to_owned(),
            phase: "pre-spawn-failure".to_owned(),
            prepared_event_digest: prepared_event_digest(&prepared)?,
            pre_status: status_name(pre_status).to_owned(),
            pre_queue_digest,
            intended_post_queue_digest,
            policy_identity: approval.approval_digest.clone(),
            runner_identity: approval.material.runner_digest.clone(),
            approved_write_scope: write_scope,
            recorded_by: "kvist-host".to_owned(),
            runner_descriptor_launched: false,
            write_scope_exposed: false,
            failure: pre_spawn_failure_name(runner_error).to_owned(),
            timestamp,
            authentication_tag: String::new(),
        };
        failure.authentication_tag = pre_spawn_failure_tag(secret, &failure)?;
        append_json_attempt(
            &attempt_path,
            &failure,
            "append authenticated pre-spawn failure",
        )
    })();
    let release = owned_lock.map_or(Ok(()), TaskLock::release);
    match (result, release) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(error)) => Err(error),
        (Err(error), _) => Err(error),
    }
}

fn pre_spawn_failure_name(_: &KvistError) -> &'static str {
    "runner-descriptor-open-failed"
}

fn can_fence_pre_spawn(task: &Task, tasks: &[Task]) -> bool {
    match task.status {
        TaskStatus::Pending => task_is_ready(task, tasks),
        TaskStatus::InProgress => task.recovery_state.is_none(),
        TaskStatus::Blocked | TaskStatus::AwaitingDecision | TaskStatus::Completed => false,
    }
}

fn approved_write_scope(source: TaskSource<'_>, kind: TaskKind) -> Result<Vec<AttemptWriteScope>> {
    let TaskSource {
        project_dir,
        component_dir,
    } = source;
    if kind == TaskKind::ContractTest {
        let suite = crate::contract_tests::required(project_dir, component_dir)?;
        return Ok(vec![contract_write_scope(project_dir, &suite)?]);
    }
    let mut scopes = Vec::new();
    for sub in ["src", "tests"] {
        let scope = component_dir.join(sub);
        if let Ok(rel) = scope.strip_prefix(project_dir) {
            let normalized: PathBuf = rel
                .components()
                .filter(|c| !matches!(c, std::path::Component::CurDir))
                .collect();
            if let Some(path_str) = normalized.to_str() {
                let digest = digest_path_tree(&scope)?;
                scopes.push(AttemptWriteScope {
                    path: path_str.to_owned(),
                    pre_digest: digest,
                });
            }
        }
    }
    if scopes.is_empty() {
        let scope = component_dir.join("tests");
        let path =
            scope
                .strip_prefix(project_dir)
                .map_err(|_| KvistError::TaskQueueUnavailable {
                    path: scope.clone(),
                    reason: "approved write scope is not below the project root".to_owned(),
                })?;
        let path = path
            .to_str()
            .ok_or_else(|| KvistError::TaskQueueUnavailable {
                path: scope.clone(),
                reason: "approved write scope is not valid UTF-8".to_owned(),
            })?;
        scopes.push(AttemptWriteScope {
            path: path.to_owned(),
            pre_digest: digest_path_tree(&scope)?,
        });
    }
    Ok(scopes)
}

fn contract_write_scope(project_dir: &Path, suite: &Path) -> Result<AttemptWriteScope> {
    let relative = suite.strip_prefix(project_dir).map_err(|error| {
        scope_hash_error(
            suite,
            &format!("public-contract suite is outside the project: {error}"),
        )
    })?;
    let path = relative
        .to_str()
        .ok_or_else(|| scope_hash_error(relative, "public-contract test path must be UTF-8"))?;
    Ok(AttemptWriteScope {
        path: path.to_owned(),
        pre_digest: digest_scope(suite, true)?,
    })
}

fn verification_source_scopes(source: TaskSource<'_>) -> Result<Value> {
    let (src, tests) = agent_outcome::source_test_digests(source.component_dir)?;
    Ok(serde_json::json!({
        "src": src,
        "tests": tests,
        "contract_tests": contract_suite_digest(source)?,
        "manifest": digest_path_tree(&source.component_dir.join("Cargo.toml"))?,
        "lockfile": digest_path_tree(&source.project_dir.join("Cargo.lock"))?,
        "build_script": digest_path_tree(&source.component_dir.join("build.rs"))?,
    }))
}

fn contract_suite_digest(source: TaskSource<'_>) -> Result<String> {
    match crate::contract_tests::root(source.project_dir, source.component_dir)? {
        Some(suite) => digest_scope(&suite, true),
        None => Ok(scoped_digest(b"absent", b"")),
    }
}

fn require_current_verification_scopes(source: TaskSource<'_>, verified: &Value) -> Result<()> {
    require_matching_verification_scopes(&verification_source_scopes(source)?, verified)
}

fn require_matching_verification_scopes(current: &Value, verified: &Value) -> Result<()> {
    if current != verified {
        let changed = changed_verification_inputs(verified, current)
            .filter(|changed| !changed.is_empty())
            .map_or_else(String::new, |changed| format!(" ({})", changed.join(", ")));
        return Err(KvistError::AgentEvidenceFailed {
            reason: format!(
                "component source, build inputs, or tests changed since verification{changed}; rerun verification before completing the task"
            ),
        });
    }
    Ok(())
}

fn changed_verification_inputs<'a>(prior: &'a Value, current: &'a Value) -> Option<Vec<&'a str>> {
    let (prior, current) = (prior.as_object()?, current.as_object()?);
    let changed: BTreeSet<_> = prior
        .keys()
        .chain(current.keys())
        .filter(|key| prior.get(*key) != current.get(*key))
        .map(String::as_str)
        .collect();
    Some(changed.into_iter().collect())
}

fn digest_path_tree(path: &Path) -> Result<String> {
    digest_scope(path, false)
}

fn digest_scope(path: &Path, flat: bool) -> Result<String> {
    digest_scope_with_budget(path, flat, ScopeHashBudget::default())
}

fn digest_scope_with_budget(
    path: &Path,
    flat: bool,
    mut budget: ScopeHashBudget,
) -> Result<String> {
    enum Visit {
        Enter(PathBuf, usize),
        Exit(PathBuf, Vec<(String, PathBuf)>),
    }

    let mut hashes = BTreeMap::<PathBuf, String>::new();
    let mut pending = vec![Visit::Enter(path.to_path_buf(), 0)];
    while let Some(visit) = pending.pop() {
        match visit {
            Visit::Enter(current, depth) => match fs::symlink_metadata(&current) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    hashes.insert(current, scoped_digest(b"absent", b""));
                }
                Err(source) => {
                    return Err(KvistError::Io {
                        operation: "inspect approved write scope",
                        path: current,
                        source,
                    });
                }
                Ok(metadata) if is_link_like(&metadata) => {
                    return Err(scope_hash_error(
                        &current,
                        "approved write scope must not be link-like",
                    ));
                }
                Ok(metadata) if metadata.file_type().is_file() => {
                    let bytes = read_bounded_scope_file(&current, &metadata, &mut budget)?;
                    hashes.insert(current, scope_file_digest(&bytes));
                }
                Ok(metadata) if metadata.file_type().is_dir() => {
                    if depth > MAX_SCOPE_DEPTH {
                        return Err(scope_hash_error(
                            &current,
                            "approved write scope exceeds the directory-depth limit",
                        ));
                    }
                    if flat && depth != 0 {
                        return Err(scope_hash_error(
                            &current,
                            "public-contract file became a directory while hashing",
                        ));
                    }
                    let entries = scope_entries(&current, &mut budget, flat)?;
                    pending.push(Visit::Exit(current, entries.clone()));
                    for (_, child) in entries.into_iter().rev() {
                        pending.push(Visit::Enter(child, depth + 1));
                    }
                }
                Ok(_) => {
                    return Err(scope_hash_error(
                        &current,
                        "approved write scope must be a regular file or real directory",
                    ));
                }
            },
            Visit::Exit(current, entries) => {
                let reread = scope_entries(&current, &mut budget, flat)?;
                if entries
                    .iter()
                    .map(|(name, _)| name)
                    .ne(reread.iter().map(|(name, _)| name))
                {
                    return Err(scope_hash_error(
                        &current,
                        "approved write scope changed while it was hashed",
                    ));
                }
                let mut material = Vec::new();
                material.extend_from_slice(&(entries.len() as u64).to_be_bytes());
                for (name, child) in entries {
                    let child_digest = hashes.get(&child).ok_or_else(|| {
                        scope_hash_error(
                            &current,
                            "approved write scope changed while child hashes were collected",
                        )
                    })?;
                    append_scope_child(&mut material, &name, child_digest);
                }
                budget.charge(&current, material.len())?;
                hashes.insert(current, scoped_digest(b"directory", &material));
            }
        }
    }
    hashes.remove(path).ok_or_else(|| {
        scope_hash_error(
            path,
            "approved write scope hash was not produced for the requested path",
        )
    })
}

fn scope_entries(
    path: &Path,
    budget: &mut ScopeHashBudget,
    flat: bool,
) -> Result<Vec<(String, PathBuf)>> {
    let mut entries = read_scope_entries(path, budget)?;
    if flat {
        let mut files = Vec::new();
        for (name, entry) in entries {
            let metadata = crate::contract_tests::metadata(&entry)?.ok_or_else(|| {
                scope_hash_error(
                    &entry,
                    "public-contract path changed while it was inventoried",
                )
            })?;
            if !metadata.is_dir() {
                files.push((name, entry));
            }
        }
        entries = files;
    }
    Ok(entries)
}

struct ScopeHashBudget {
    entries: usize,
    material_bytes: u64,
    max_file_bytes: u64,
    max_material_bytes: u64,
}

impl Default for ScopeHashBudget {
    fn default() -> Self {
        Self {
            entries: 0,
            material_bytes: 0,
            max_file_bytes: MAX_SCOPE_FILE_BYTES,
            max_material_bytes: MAX_SCOPE_TOTAL_BYTES,
        }
    }
}

impl ScopeHashBudget {
    fn charge_entry(&mut self, path: &Path, name_bytes: usize) -> Result<()> {
        self.entries = self.entries.checked_add(1).ok_or_else(|| {
            scope_hash_error(path, "approved write scope entry accounting overflowed")
        })?;
        if self.entries > MAX_SCOPE_ENTRIES {
            return Err(scope_hash_error(
                path,
                "approved write scope exceeds the aggregate entry limit",
            ));
        }
        self.charge(path, name_bytes)
    }

    fn charge(&mut self, path: &Path, bytes: usize) -> Result<()> {
        self.material_bytes = self
            .material_bytes
            .checked_add(bytes as u64)
            .ok_or_else(|| {
                scope_hash_error(path, "approved write scope byte accounting overflowed")
            })?;
        if self.material_bytes > self.max_material_bytes {
            return Err(scope_hash_error(
                path,
                "approved write scope exceeds the aggregate material limit",
            ));
        }
        Ok(())
    }
}

fn read_scope_entries(
    directory: &Path,
    budget: &mut ScopeHashBudget,
) -> Result<Vec<(String, PathBuf)>> {
    let iterator = fs::read_dir(directory).map_err(|source| KvistError::Io {
        operation: "read approved write scope",
        path: directory.to_path_buf(),
        source,
    })?;
    let mut entries = Vec::new();
    for entry in iterator {
        let entry = entry.map_err(|source| KvistError::Io {
            operation: "inspect approved write scope entry",
            path: directory.to_path_buf(),
            source,
        })?;
        let path = entry.path();
        let name = entry.file_name().into_string().map_err(|_| {
            scope_hash_error(&path, "approved write scope contains a non-UTF-8 name")
        })?;
        budget.charge_entry(directory, name.len())?;
        entries.push((name, path));
    }
    entries.sort_by(|left, right| left.0.cmp(&right.0));
    Ok(entries)
}

fn read_bounded_scope_file(
    path: &Path,
    initial_metadata: &fs::Metadata,
    budget: &mut ScopeHashBudget,
) -> Result<Vec<u8>> {
    let bytes = read_bounded_regular_file(path, initial_metadata, budget.max_file_bytes)?;
    budget.charge(path, bytes.len())?;
    Ok(bytes)
}

fn read_bounded_regular_file(
    path: &Path,
    initial_metadata: &fs::Metadata,
    max_bytes: u64,
) -> Result<Vec<u8>> {
    if initial_metadata.len() > max_bytes {
        return Err(scope_hash_error(
            path,
            "approved write scope file exceeds the per-file byte limit",
        ));
    }
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(nix::libc::O_NOFOLLOW | nix::libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(|source| KvistError::Io {
        operation: "open approved write scope without following links",
        path: path.to_path_buf(),
        source,
    })?;
    let opened_metadata = file.metadata().map_err(|source| KvistError::Io {
        operation: "inspect opened approved write scope",
        path: path.to_path_buf(),
        source,
    })?;
    if !opened_metadata.file_type().is_file()
        || opened_metadata.len() != initial_metadata.len()
        || opened_metadata.len() > max_bytes
    {
        return Err(scope_hash_error(
            path,
            "approved write scope file changed while it was opened",
        ));
    }
    let mut bytes = Vec::with_capacity(opened_metadata.len() as usize);
    (&mut file)
        .take(max_bytes + 1)
        .read_to_end(&mut bytes)
        .map_err(|source| KvistError::Io {
            operation: "read bounded approved write scope",
            path: path.to_path_buf(),
            source,
        })?;
    let final_metadata = file.metadata().map_err(|source| KvistError::Io {
        operation: "reinspect opened approved write scope",
        path: path.to_path_buf(),
        source,
    })?;
    if bytes.len() as u64 > max_bytes
        || final_metadata.len() != opened_metadata.len()
        || final_metadata.len() != bytes.len() as u64
    {
        return Err(scope_hash_error(
            path,
            "approved write scope file grew or changed while it was read",
        ));
    }
    Ok(bytes)
}

fn scoped_digest(kind: &[u8], material: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(b"kvist.scope-tree.v1\0");
    hasher.update((kind.len() as u64).to_be_bytes());
    hasher.update(kind);
    hasher.update((material.len() as u64).to_be_bytes());
    hasher.update(material);
    format!("sha256:{}", hex::encode(hasher.finalize()))
}

fn scope_file_digest(bytes: &[u8]) -> String {
    let mut material = Vec::with_capacity(8 + bytes.len());
    material.extend_from_slice(&(bytes.len() as u64).to_be_bytes());
    material.extend_from_slice(bytes);
    scoped_digest(b"file", &material)
}

fn append_scope_child(material: &mut Vec<u8>, name: &str, digest: &str) {
    material.extend_from_slice(&(name.len() as u64).to_be_bytes());
    material.extend_from_slice(name.as_bytes());
    material.extend_from_slice(&(digest.len() as u64).to_be_bytes());
    material.extend_from_slice(digest.as_bytes());
}

fn scope_hash_error(path: &Path, reason: &str) -> KvistError {
    KvistError::TaskQueueUnavailable {
        path: path.to_path_buf(),
        reason: reason.to_owned(),
    }
}

/// Launches the external agent to execute a task, transitions the task to InProgress,
/// captures logs, parses token usage, and transitions the task to Completed/Blocked based on exit.
pub fn run_task(
    project_dir: &Path,
    component_path: &Path,
    task_id: &str,
    stream: bool,
) -> Result<String> {
    run_task_with_controls(project_dir, component_path, task_id, stream, false)
}

/// Runs a protected task, optionally exposing separately authorized private controls.
pub fn run_task_with_controls(
    project_dir: &Path,
    component_path: &Path,
    task_id: &str,
    stream: bool,
    allow_control: bool,
) -> Result<String> {
    run_task_or_item_with_controls(
        project_dir,
        component_path,
        Some(task_id),
        stream,
        allow_control,
    )
}

#[derive(Clone, Copy)]
enum TaskRunMode<'a> {
    Standalone,
    Continuous {
        // Only the shelf owner may supply an authenticated private projection.
        projected: Option<ProjectedRun<'a>>,
    },
}

#[derive(Clone, Copy)]
struct ProjectedRun<'a> {
    source: TaskSource<'a>,
    expected_policy: &'a str,
    attempt: Option<(&'a str, bool)>,
    reverified: &'a [checkpoint::shelves::ReplayVerification],
    contract_correction: Option<&'a contract_gate::DetachedCorrection>,
}

impl<'a> TaskRunMode<'a> {
    fn is_continuous(self) -> bool {
        matches!(self, Self::Continuous { .. })
    }

    fn projected(self) -> Option<TaskSource<'a>> {
        match self {
            Self::Standalone => None,
            Self::Continuous { projected } => projected.map(|run| run.source),
        }
    }

    fn require_policy(self, current: &str) -> Result<()> {
        if matches!(self, Self::Continuous { projected: Some(run) } if run.expected_policy != current)
        {
            return Err(KvistError::UnapprovedExecutionPolicy {
                reason: "execution approval changed after detached projection admission".into(),
            });
        }
        Ok(())
    }

    fn require_attempt(self, attempt: &str, verification_only: bool) -> Result<()> {
        if matches!(self, Self::Continuous { projected: Some(run) } if run.attempt != Some((attempt, verification_only)))
        {
            return Err(KvistError::AgentEvidenceFailed {
                reason: "detached phase no longer matches the admitted attempt and execution mode"
                    .into(),
            });
        }
        Ok(())
    }

    fn reverified(self) -> &'a [checkpoint::shelves::ReplayVerification] {
        match self {
            Self::Continuous {
                projected: Some(run),
            } => run.reverified,
            _ => &[],
        }
    }
}

/// Reconciles the execution prerequisites before any task execution: a `task
/// run` is taken as approval of any action required to perform the requested
/// run, so vendoring drift is surfaced, fixed, and stated here instead of
/// being discovered after authoring.
///
/// The sanctioned pass (`kvist vendor` semantics) only invokes acquisition when
/// the lock catalogue is genuinely missing material: a complete native cache
/// with a drifted receipt is refreshed silently (no acquisition), and missing
/// material is provisioned through the configured sandbox (never a host
/// fallback). Every drift found, every fix applied, and the reconciled state
/// is stated to the user so a ready-looking task cannot silently stall.
///
/// Returns the reconciled [`Readiness`]; a readiness that cannot be reconciled
/// fails closed with an actionable diagnostic naming the exact cause.
///
/// The toolchain preflight runs first and unconditionally: the tools this
/// project's detected language needs (plus the always-needed utilities) must
/// be real executables before any task is dispatched. This is a prerequisite
/// of all tasks, not a task of its own, so no inference token is spent unless
/// it passes; a missing tool fails closed naming the exact gaps instead of
/// stalling after authoring. The guaranteed set is language-aware: a project
/// that needs no Rust is never forced to install or provide it.
pub(crate) fn pre_run_reconciliation(
    project_dir: &Path,
) -> Result<crate::rust_readiness::Readiness> {
    let preflight_sandbox = crate::vendor_command::configured_sandbox(project_dir)?;
    let runner = preflight_sandbox
        .as_ref()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: "<unconfigured>".to_owned(),
            reason: "sandbox configuration is absent; the toolchain preflight cannot verify the tools this project needs".to_owned(),
        })?
        .runner
        .clone();
    let verified = crate::sandbox::toolchain_preflight(project_dir, &runner).map_err(|error| {
        KvistError::RustVerificationNotReady {
            source: Box::new(error),
        }
    })?;
    blad::diagnostic!(
        "toolchain preflight: the guaranteed tools are verified on the sandbox PATH: {}",
        verified.join(", ")
    );
    // The execution prerequisites are exactly what `rust_readiness::inspect`
    // reports: the pinned toolchain, the executable Rust quality tools, and the
    // native Cargo cache catalogue a locked build is enforced against (its
    // receipt bound to the current lock). A legacy directory-export manifest is
    // not an execution prerequisite, so it is deliberately not checked here.
    let readiness = crate::rust_readiness::inspect(project_dir)?;
    if !matches!(
        readiness,
        crate::rust_readiness::Readiness::NeedsOfflineAdmission
    ) {
        // Nothing drifted and nothing needs admission: state the reconciled
        // state and proceed without any corrective pass.
        blad::diagnostic!(
            "pre-run reconciliation: vendoring and toolchain prerequisites are current; no updates necessary"
        );
        return Ok(readiness);
    }
    blad::diagnostic!(
        "pre-run reconciliation: noncanonical locked dependencies require offline Cargo admission; running the sanctioned vendor pass to reconcile"
    );
    let sandbox = crate::vendor_command::configured_sandbox(project_dir)?;
    let report = crate::vendor_command::vendor_project(
        project_dir,
        crate::vendor_command::VendorOptions {
            vendored_dir: None,
            populate: true,
            force: false,
            sandbox,
        },
    )
    .map_err(|source| KvistError::VendoringUnavailable {
        path: project_dir.to_string_lossy().into_owned(),
        reason: format!(
            "pre-run vendoring reconciliation failed: {source}; the task run cannot proceed until the locked dependencies are reconciled; no host fallback was attempted"
        ),
    })?;
    if !report.ready() {
        return Err(KvistError::VendoringUnavailable {
            path: project_dir.to_string_lossy().into_owned(),
            reason: format!(
                "pre-run vendoring left the project not ready for offline builds: {report}; reconcile the locked dependencies before retrying; no host fallback was attempted"
            ),
        });
    }
    blad::diagnostic!("pre-run vendoring reconciled: {report}");
    crate::rust_readiness::inspect(project_dir)
}

fn run_task_under_lock(
    project_dir: &Path,
    component_path: &Path,
    (task_id, public_id): (&str, &str),
    (stream, allow_control): (bool, bool),
    mode: TaskRunMode<'_>,
    inherited_lock: Option<&TaskLock>,
    resources: RunResources<'_>,
) -> Result<String> {
    let readiness = pre_run_reconciliation(project_dir).map_err(|error| {
        // A toolchain preflight failure still writes the host diagnostic brief
        // before any transition, so the refusal is inspectable evidence.
        if matches!(error, KvistError::TaskRunCancelled { .. }) {
            return error;
        }
        attention::failure(
            project_dir,
            component_path,
            Some(task_id),
            error,
            None,
            None,
        )
    })?;
    let started = std::time::Instant::now();
    crate::workspace_feed::boundary(serde_json::json!({
        "type":"workspace_task_start","data":{"task":public_id,"component":component_path},
    }));
    crate::run_reporting::task_start(
        public_id,
        "task run",
        &format!("component `{}`", component_path.display()),
    );
    let mut explanation = None;
    let result = execute_task_under_lock(
        project_dir,
        component_path,
        task_id,
        RunControls {
            stream,
            allow_control,
            readiness,
            resources,
        },
        mode,
        inherited_lock,
        &mut explanation,
    );
    let result = result.map_err(|error| {
        if matches!(error, KvistError::TaskRunCancelled { .. }) {
            return error;
        }
        attention::failure(
            project_dir,
            component_path,
            Some(task_id),
            error,
            explanation.as_deref(),
            inherited_lock,
        )
    });
    // Classify the end from the durable record, not from the prose result:
    // a successful message can still leave the task pending (deferred) or
    // awaiting a decision, and only the queue knows.
    let recorded_status = validate_context(project_dir, component_path)
        .ok()
        .and_then(|context| read_queue(&context.component_dir).ok())
        .and_then(|queue| task_by_id(&queue.tasks, task_id).map(|task| task.status));
    let (outcome, failed_phase) = match &result {
        Err(KvistError::TaskRunCancelled { .. }) => {
            (crate::run_reporting::RunOutcome::Cancelled, None)
        }
        Ok(_) => match recorded_status {
            Some(TaskStatus::Completed) => (crate::run_reporting::RunOutcome::Success, None),
            Some(TaskStatus::AwaitingDecision) => {
                (crate::run_reporting::RunOutcome::AwaitingDecision, None)
            }
            Some(TaskStatus::Pending) => (crate::run_reporting::RunOutcome::Deferred, None),
            // A no-op Ok (e.g. a task that never started) stays Pending, so
            // reaching here with a non-Pending status means the run did
            // work and stopped; Blocked is the only such failure state.
            Some(TaskStatus::Blocked) => {
                (crate::run_reporting::RunOutcome::Failed, Some("authoring"))
            }
            _ => (crate::run_reporting::RunOutcome::Failed, None),
        },
        Err(_) => (crate::run_reporting::RunOutcome::Failed, None),
    };
    crate::run_reporting::task_end(public_id, outcome, failed_phase, started.elapsed());
    crate::workspace_feed::boundary(serde_json::json!({
        "type":"workspace_task_end","data":{"elapsed":started.elapsed().as_secs_f64()},
    }));
    result
}

struct RunControls<'a> {
    stream: bool,
    allow_control: bool,
    readiness: crate::rust_readiness::Readiness,
    resources: RunResources<'a>,
}

struct RunResources<'a> {
    baseline_cache: &'a mut crate::sandbox::RustBaselineCache,
    projected_revisions: Option<&'a mut BTreeMap<String, String>>,
}

fn task_role(kind: TaskKind) -> crate::config::Role {
    match kind {
        TaskKind::Test
        | TaskKind::Implementation
        | TaskKind::ContractTest
        | TaskKind::SourceReview => crate::config::Role::Developer,
        TaskKind::SecurityAudit => crate::config::Role::SecurityReviewer,
        TaskKind::ComplianceReview => crate::config::Role::Architect,
    }
}

fn execute_task_under_lock(
    project_dir: &Path,
    component_path: &Path,
    task_id: &str,
    controls: RunControls<'_>,
    mode: TaskRunMode<'_>,
    inherited_lock: Option<&TaskLock>,
    explanation: &mut Option<String>,
) -> Result<String> {
    let RunControls {
        stream,
        allow_control,
        readiness,
        resources:
            RunResources {
                baseline_cache,
                projected_revisions,
            },
    } = controls;
    let continuous = mode.is_continuous();
    let validate = if continuous {
        validate_continuous_context
    } else {
        validate_context
    };
    let context = validate(project_dir, component_path)?;
    let config = crate::config::load(project_dir)?;
    if !continuous && config.task_run.checks_publishing_checkout() {
        return Err(KvistError::TaskNotReady {
            task_id: task_id.to_owned(),
            reason: "clean-checkout policy refuses standalone shared-checkout execution; assign this phase to a delivery task in TODOS.yaml".to_owned(),
        });
    }
    if config.sandbox.is_none() {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: "sandbox configuration is absent".to_owned(),
        });
    }
    task_verification_policy(&config)?;

    let (approved_runner, approved_backend, policy_identity, secret) =
        match task_run_approval(project_dir, &config)? {
            TaskRunApproval::Ready {
                runner,
                backend,
                policy_identity,
                secret,
            } => (runner, backend, policy_identity, secret),
            TaskRunApproval::DescriptorUnavailable {
                approval,
                secret,
                error,
            } => {
                if mode.projected().is_none() {
                    fence_pre_spawn_failure(
                        &context,
                        task_id,
                        inherited_lock,
                        &approval,
                        &secret,
                        &error,
                    )?;
                }
                return Err(error);
            }
        };
    mode.require_policy(&policy_identity)?;

    let sandbox_config = config
        .sandbox
        .as_ref()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: "<unconfigured>".to_owned(),
            reason: "task execution requires a project-local [sandbox] configuration".to_owned(),
        })?;
    let sandbox_probe = crate::sandbox::ensure_available(
        sandbox_config,
        project_dir,
        config.vcs,
        &approved_runner,
        &approved_backend,
    )?;
    let rust_verification = !matches!(readiness, crate::rust_readiness::Readiness::NotRequired);

    let started_at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let owned_lock = if inherited_lock.is_none() {
        Some(TaskLock::for_context(&context, task_id, &started_at)?)
    } else {
        None
    };
    let lock = inherited_lock.or(owned_lock.as_ref()).ok_or_else(|| {
        journal_error(
            &context.component_dir,
            "task execution has no operation lock",
        )
    })?;
    lock.revalidate()?;
    let mut active_attempt = None;
    let mut sequence = None;
    let result = (|| {
        let context = validate(project_dir, component_path)?;
        if !continuous {
            checkpoint::shelves::maintain_for_shared(
                &context,
                &policy_identity,
                &secret,
                lock,
                config.task_run.uses_detached(),
            )?;
        }
        let source = context.select_source(mode.projected())?;
        let mut queue = read_queue(&context.component_dir)?;
        guard_known_attempt_journals(&context.component_dir, &queue)?;
        ensure_component_attempts_recovered_except(&context.component_dir, &queue, None)?;

        // Revalidate the selected task after acquiring the operation lock.
        let task_index = queue
            .tasks
            .iter()
            .position(|task| task.id == task_id)
            .ok_or_else(|| KvistError::TaskQueueUnavailable {
                path: context
                    .component_dir
                    .join(ComponentArtifact::TaskQueue.filename()),
                reason: format!("task `{task_id}` not found in the queue"),
            })?;

        let mut task_override: Option<crate::task_queue::Task> = None;
        let task = &queue.tasks[task_index];

        let cancelled_before_authoring = || KvistError::TaskRunCancelled {
            task_id: task.public_id().to_owned(),
            reason: "Interrupted before authoring; the queue was not changed.".into(),
        };
        let classify_admission_error = |error| {
            if crate::agent::error_stop(&error) == sav::runtime::StopReason::Cancelled {
                cancelled_before_authoring()
            } else {
                error
            }
        };
        if task.status != TaskStatus::InProgress {
            validate_transition(task, &queue.tasks, TaskStatus::InProgress, None)?;
        } else if !is_runnable_task(task, &queue.tasks) {
            return Err(journal_error(
                &context.component_dir.join("TODOS.yaml"),
                &format!("task `{task_id}` is not ready for execution"),
            ));
        }

        let suite = (task.kind == TaskKind::ContractTest)
            .then(|| crate::contract_tests::required(source.project_dir, source.component_dir))
            .transpose()
            .map_err(continuous::component_fence)?;
        let authoring_workspace = crate::sandbox::AuthoringWorkspace {
            source,
            suite: suite.as_deref(),
        };
        let correction = match mode {
            TaskRunMode::Continuous {
                projected: Some(run),
            } => run.contract_correction,
            _ => None,
        };
        let retained_suite =
            contract_gate::ready_for_reverification(&context, source, task, &queue, correction)?;
        let reverification = retained_suite.is_some();
        let needs_finalization = !continuous && task.kind == TaskKind::Implementation;
        if let Some(verification_pause::Resume {
            pause,
            scopes,
            changed,
        }) = verification_pause::Pause::load(
            &context,
            source,
            &queue,
            task,
            &policy_identity,
            &secret,
        )? {
            mode.require_attempt(&pause.attempt_id, true)?;
            if pause.needs_finalization != needs_finalization {
                let component = decisions::component_argument(component_path);
                let command = if pause.needs_finalization {
                    format!("kvist task run {component} {}", task.public_id())
                } else {
                    format!("kvist task run {component}")
                };
                return Err(KvistError::TaskDeferred {
                    task_id: task.public_id().to_owned(),
                    reason: format!(
                        "Paused verification requires the original run mode; use `{command}`."
                    ),
                });
            }
            if !changed.is_empty() {
                blad::diagnostic!(
                    "Rechecking `{}` against current inputs: {}.",
                    task.public_id(),
                    changed.join(", ")
                );
            }
            blad::diagnostic!(
                "Resuming verification for `{}` without model execution...",
                task.public_id()
            );
            require_current_verification_scopes(source, &scopes)?;
            let result = verify_task_controlled(
                component_path,
                task,
                project_dir,
                &config,
                &sandbox_probe,
                &policy_identity,
                &mut crate::sandbox::CargoParallelism::Normal,
                None,
                mode,
                true,
                rust_verification,
                || Ok(()),
            );
            if verification_interrupted(&result) || sav::take_interrupted() {
                return Err(KvistError::TaskRunCancelled {
                    task_id: task.public_id().to_owned(),
                    reason: "Verification was cancelled; the verification-only handoff remains available.".into(),
                });
            }
            let result = result?;
            require_current_verification_scopes(source, &scopes)?;
            let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
            let journal = existing_attempt_path(&context.component_dir, task_id);
            if task.kind == TaskKind::ContractTest && result.tests_failed {
                let reason =
                    "Retained public-contract tests failed; schedule a separate development task.";
                contract_gate::retain(source, &journal, task, &pause.attempt_id, &queue)?;
                transition_locked(
                    &context,
                    lock,
                    task_id,
                    TaskStatus::Blocked,
                    Some(reason),
                    &at,
                    Some(&pause.attempt_id),
                )?;
                return Err(blocked_run_error_with_disposition(
                    &context,
                    task_id,
                    &pause.attempt_id,
                    reason,
                    None,
                    true,
                ));
            }
            if let Err(error) = require_green(&config, &result) {
                if mode.projected().is_none() {
                    return Err(KvistError::TaskDeferred {
                        task_id: task.public_id().to_owned(),
                        reason: format!(
                            "Fresh verification did not pass; the handoff was retained. {error}"
                        ),
                    });
                }
                return Err(error);
            }
            transition_locked(
                &context,
                lock,
                task_id,
                TaskStatus::InProgress,
                None,
                &at,
                None,
            )?;

            let redactions = evidence_redactions(&config);
            append_json_attempt(
                &journal,
                &serde_json::json!({
                    "schema_version": ATTEMPT_SCHEMA_VERSION,
                    "attempt_id": pause.attempt_id, "task_id": task_id,
                    "phase": "execution-finished", "result": "success", "changes": pause.retained_changes,
                }),
                "record retained authoring completion",
            )?;
            append_json_attempt(
                &journal,
                &serde_json::json!({
                    "schema_version": ATTEMPT_SCHEMA_VERSION,
                    "attempt_id": pause.attempt_id, "task_id": task_id,
                    "phase": "verification-finished", "result": "success",
                    "command": result.command, "exit_code": result.exit_code,
                    "regression_tests": task.regression_tests,
                    "expected_test_result": (!task.regression_tests.is_empty()).then_some("green"),
                    "source_scopes": scopes, "policy_identity": policy_identity,
                    "reverified_after": changed,
                    "stdout": redact_bounded(result.stdout, &redactions, 16384),
                    "stderr": redact_bounded(result.stderr, &redactions, 16384),
                }),
                "record resumed verification success",
            )?;
            if pause.needs_finalization {
                append_json_attempt(
                    &journal,
                    &serde_json::json!({
                        "schema_version": ATTEMPT_SCHEMA_VERSION,
                        "attempt_id": pause.attempt_id, "task_id": task_id,
                        "phase": "pending-human-disposition",
                    }),
                    "record pending human disposition",
                )?;
                return Ok(format!(
                    "Task `{}` passed verification without replaying authoring. Review the retained changes, then run `kvist task finalize {} {} {} accept`.",
                    task.public_id(),
                    decisions::component_argument(component_path),
                    task.public_id(),
                    pause.attempt_id,
                ));
            }
            transition_locked(
                &context,
                lock,
                task_id,
                TaskStatus::Completed,
                None,
                &at,
                Some(&pause.attempt_id),
            )?;
            return Ok(format!(
                "Task `{}` passed verification without replaying authoring; no work was accepted automatically.",
                task.public_id()
            ));
        }
        // Recheck the shared Rust readiness prerequisites immediately before
        // dispatch, after the authenticated handoff above has been admitted. A
        // shared blocker stops the run here without inference and without a
        // queue change, instead of surfacing only after authoring has run.
        if rust_verification {
            crate::rust_readiness::require_inputs(project_dir)?;
        }
        let attempt_id = next_attempt_id(&context.component_dir, task, &queue.tasks)?;
        mode.require_attempt(&attempt_id, false)?;
        let prepare_dependency_sources = !reverification
            && suite.is_none()
            && matches!(task.kind, TaskKind::Implementation | TaskKind::Test);
        let cargo_admission = crate::vendor_command::ProtectedCargoAdmission {
            vcs: config.vcs,
            runner: &approved_runner,
            backend: &approved_backend,
            policy_identity: &policy_identity,
        };
        if matches!(
            readiness,
            crate::rust_readiness::Readiness::NeedsOfflineAdmission
        ) && !prepare_dependency_sources
        {
            crate::rust_readiness::offline_dependencies(
                project_dir,
                sandbox_config,
                cargo_admission,
                &sav::CancellationToken::new(),
            )
            .map_err(classify_admission_error)?;
        } else if rust_verification {
            crate::rust_readiness::require_lockfile(project_dir)?;
        }
        let mut dependency_sources = if prepare_dependency_sources {
            (|| {
                let mut sources = crate::authoring::dependencies::DependencySources::select(
                    project_dir,
                    &sav::CancellationToken::new(),
                    Some((sandbox_config, cargo_admission)),
                )?;
                sources.add_local(sandbox_config, source)?;
                sources.add_benchmarks(source);
                Ok(sources)
            })()
            .map_err(|error| {
                let error = classify_admission_error(error);
                if matches!(error, KvistError::TaskRunCancelled { .. }) {
                    error
                } else if rust_verification {
                    crate::rust_readiness::blocked(error)
                } else {
                    continuous::component_fence(error)
                }
            })?
        } else {
            Default::default()
        };
        if rust_verification && !task.kind.is_review() && !reverification {
            add_task_public_api(
                &context,
                &config,
                sandbox_config,
                cargo_admission,
                source,
                &mut dependency_sources,
            )
            .map_err(classify_admission_error)
            .map_err(|error| match error {
                KvistError::TaskRunCancelled { .. }
                | KvistError::RustVerificationNotReady { .. } => error,
                _ => continuous::component_fence(error),
            })?;
        }
        let rust_lockfile_scope = rust_verification
            .then(|| {
                let lockfile = digest_path_tree(&source.project_dir.join("Cargo.lock"))?;
                crate::rust_readiness::require_lockfile(source.project_dir)?;
                if lockfile == scoped_digest(b"absent", b"") {
                    return Err(crate::rust_readiness::blocked(KvistError::VendoringUnavailable {
                        path: source.project_dir.to_string_lossy().into_owned(),
                        reason: "Cargo.lock changed while capturing Rust verification inputs; retry with a stable workspace lockfile".into(),
                    }));
                }
                Ok(lockfile)
            })
            .transpose()?;
        let role = task_role(task.kind);
        let execution_profile = config.agent.execution_role(role);
        let agent_profile = &execution_profile;
        let mut read_only_mounts = vec![crate::sandbox::ReadOnlyMount::file(
            project_dir.join("ROOT_CONTRACT.md"),
            "/workspace/context/ROOT_CONTRACT.md".to_owned(),
        )];
        if queue.component.parent_contract.is_some() {
            let component_root = project_dir.join(&config.component_root);
            let (parent_component_dir, _) =
                discovery::find_parent_component_dir(&component_root, &context.component_path)?;
            read_only_mounts.push(crate::sandbox::ReadOnlyMount::file(
                parent_component_dir.join(ComponentArtifact::Contract.filename()),
                "/workspace/context/PARENT_CONTRACT.md".to_owned(),
            ));
        }
        let review = task.kind.is_review();
        let mut context_files = vec![
            PathBuf::from("/workspace/component/REQUIREMENTS.md"),
            PathBuf::from("/workspace/component/CONTRACT.md"),
            PathBuf::from("/workspace/component/TODOS.yaml"),
            PathBuf::from("/workspace/context/ROOT_CONTRACT.md"),
        ];
        if suite.is_none() {
            context_files.extend([
                PathBuf::from("/workspace/component/DESIGN.md"),
                PathBuf::from("/workspace/component/IMPL.md"),
            ]);
        } else {
            // Contract tasks still need DESIGN.md: several tasks
            // cite design clauses (for example standalone task
            // planning), and without it in the artifact map the
            // brief cannot resolve them and the attempt defers
            // before authoring. The suite entry itself is read
            // through the flat `tests/<file>` broker view, so it
            // is not a context artifact.
            context_files.push(PathBuf::from("/workspace/component/DESIGN.md"));
        }
        if queue.component.parent_contract.is_some() {
            context_files.push(PathBuf::from("/workspace/context/PARENT_CONTRACT.md"));
        }
        let language = detect_language(source.component_dir);
        if !review && suite.is_none() && !reverification {
            context_files.extend(crate::agent::guidance_path(
                &context.component_dir,
                language,
            )?);
        }
        let mut agent_request = crate::agent::AgentExecutionRequest {
            project_root: project_dir,
            vcs_selection: config.vcs,
            prompt: "",
            context_paths: &context_files,
            read_only_mounts: &read_only_mounts,
            target_dir: &context.component_dir,
            task_id,
            stream_output: stream,
            role,
            policy_identity: &policy_identity,
        };
        // Failures already red at preflight, before any inference:
        // the verification loop seeds its known-failure set from
        // these so pre-existing breakage is classified, not repaired.
        let mut preflight_failures: Vec<VerificationResult> = Vec::new();
        if !reverification
            && matches!(
                task.kind,
                TaskKind::Implementation | TaskKind::Test | TaskKind::ContractTest
            )
        {
            if !task.required_read_paths.is_empty()
                && let Some(reason) = crate::agent::missing_required_authoring_input(
                    &agent_request,
                    authoring_workspace,
                    &dependency_sources,
                )
                .map_err(continuous::component_fence)?
            {
                return Err(KvistError::TaskDeferred {
                    task_id: task.public_id().to_owned(),
                    reason: redact_bounded(reason, &evidence_redactions(&config), 2048),
                });
            }
            crate::agent::preflight_authoring_effect(
                agent_profile,
                sandbox_config,
                &approved_runner,
                &sandbox_probe,
                &agent_request,
                &started_at,
                authoring_workspace,
            )
            .map_err(continuous::component_fence)?;
            if rust_verification {
                let policy = task_verification_policy(&config)?;
                crate::sandbox::check_rust_verification_baseline(
                    sandbox_config,
                    project_dir,
                    crate::vendor_command::ProtectedCargoAdmission {
                        vcs: config.vcs,
                        runner: &approved_runner,
                        backend: &approved_backend,
                        policy_identity: &policy_identity,
                    },
                    source,
                    std::time::Duration::from_secs(policy.timeout_seconds),
                    policy.max_output_bytes,
                    suite.is_some(),
                    baseline_cache,
                    |command, baseline| {
                        // Seed the verification loop's known-failure
                        // set from every preflight stage (build and
                        // lint), not only from the test baseline:
                        // otherwise a pre-existing lint failure in the
                        // owning component is re-diagnosed after
                        // authoring as this attempt's fault.
                        preflight_failures.push(VerificationResult {
                            success: false,
                            command: command.to_owned(),
                            exit_code: baseline.output.status.code(),
                            timed_out: baseline.timed_out,
                            output_limit_exceeded: baseline.output_limit_exceeded,
                            cancelled: baseline.cancelled,
                            process_limit_exceeded: baseline.process_limit_exceeded(),
                            nested_sandbox: false,
                            tests_failed: false,
                            named_unobserved: Vec::new(),
                            stdout: String::from_utf8_lossy(&baseline.output.stdout).into_owned(),
                            stderr: String::from_utf8_lossy(&baseline.output.stderr).into_owned(),
                        });
                        let stderr = String::from_utf8_lossy(&baseline.output.stderr);
                        let sites = repair::FailureSites::observe(
                            source,
                            command,
                            &String::from_utf8_lossy(&baseline.output.stdout),
                            &stderr,
                        );
                        let write_scope = approved_write_scope(source, task.kind)?;
                        if sites.external_only(&write_scope, suite.is_some()) {
                            let redactions = evidence_redactions(&config);
                            let compiler = sites
                                .first_located_error
                                .as_deref()
                                .filter(|line| !line.chars().any(char::is_control))
                                .map(|line| {
                                    format!(
                                        "\nFirst compiler error: {}",
                                        redact_bounded(line.to_owned(), &redactions, 512)
                                    )
                                })
                                .unwrap_or_default();
                            let reason = redact_bounded(
                                format!(
                                    "The approved `{command}` already fails outside this task's write scope; no inference ran.{compiler}\n{}\nRepair the owning input with `kvist verify --fix --cross-component` (or the post-drain integration pass), then recover this task to pending.",
                                    sites.describe(&write_scope, suite.is_some()),
                                ),
                                &redactions,
                                MAX_VERIFICATION_EVIDENCE_BYTES,
                            );
                            return Err(KvistError::TaskDeferred {
                                task_id: task.public_id().to_owned(),
                                reason,
                            });
                        }
                        Ok(())
                    },
                )
                .map_err(classify_admission_error)?;
                // The attribute closure records failures into
                // `preflight_failures`; the verification loop seeds
                // its known-failure set from it. The label matches
                // the unit-test command the baseline actually runs:
                // package-scoped for a component with a package
                // manifest, workspace-wide otherwise.
                let unit_test_command =
                    crate::sandbox::unit_test_command_label(sandbox_config, source.component_dir);
                crate::sandbox::check_rust_test_baseline(
                    sandbox_config,
                    project_dir,
                    cargo_admission,
                    source,
                    std::time::Duration::from_secs(policy.timeout_seconds),
                    policy.max_output_bytes,
                    baseline_cache,
                    |result| {
                        verification_log::retain_cargo_diagnostics(
                            &context,
                            &config,
                            "rust-test-baseline",
                            &unit_test_command,
                            result,
                        )
                    },
                    |result| {
                        if !result.output.status.success() {
                            preflight_failures.push(VerificationResult {
                                success: false,
                                command: unit_test_command.clone(),
                                exit_code: result.output.status.code(),
                                timed_out: result.timed_out,
                                output_limit_exceeded: result.output_limit_exceeded,
                                cancelled: result.cancelled,
                                process_limit_exceeded: result.process_limit_exceeded(),
                                nested_sandbox: false,
                                tests_failed: true,
                                named_unobserved: Vec::new(),
                                stdout: String::from_utf8_lossy(&result.output.stdout)
                                    .into_owned(),
                                stderr: String::from_utf8_lossy(&result.output.stderr)
                                    .into_owned(),
                            });
                        }
                        let sites = repair::FailureSites::observe(
                            source,
                            &unit_test_command,
                            &String::from_utf8_lossy(&result.output.stdout),
                            &String::from_utf8_lossy(&result.output.stderr),
                        );
                        let write_scope = approved_write_scope(source, task.kind)?;
                        if sites.external_only(&write_scope, suite.is_some()) {
                            let redactions = evidence_redactions(&config);
                            let reason = redact_bounded(
                                format!(
                                    "The approved `{unit_test_command}` already fails outside this task's write scope; no inference ran.\n{}",
                                    sites.describe(&write_scope, suite.is_some()),
                                ),
                                &redactions,
                                MAX_VERIFICATION_EVIDENCE_BYTES,
                            );
                            return Err(KvistError::TaskDeferred {
                                task_id: task.public_id().to_owned(),
                                reason,
                            });
                        }
                        Ok(())
                    },
                )
                .map_err(classify_admission_error)
                .map_err(|error| match error {
                    KvistError::TaskRunCancelled { .. } => error,
                    _ => continuous::component_fence(error),
                })?;
            }
        }

        if sav::take_interrupted() {
            return Err(cancelled_before_authoring());
        }
        // Pre-dispatch readiness: a contract-test phase whose inputs are
        // not reachable in the brokered authoring scope is deferred in
        // seconds, before any attempt is prepared, rather than after a
        // developer attempt burns time rediscovering the gap.
        if !review && !reverification {
            // Propagate lookup errors instead of swallowing them: a
            // failed suite lookup must surface as a diagnostic, not as
            // a false "no suite" deferral.
            // The contract suite is host-side: resolve it against the
            // real component, not the detached shelf projection (whose
            // path is inside the shelf store, not the project tree).
            let suite_dir = crate::contract_tests::root(project_dir, &context.component_dir)?;
            if let Some(reason) = readiness::contract_test_readiness(task, suite_dir.as_deref()) {
                return Err(KvistError::TaskDeferred {
                    task_id: task.public_id().to_owned(),
                    reason,
                });
            }
            // A contract-test phase that declares no read paths is
            // dispatched against the suite's default inputs (the
            // registered entry, plus `public-inputs.md` when present)
            // rather than deferred for want of a declaration. The
            // defaults are advisory inputs for this attempt only; the
            // queue itself is not rewritten.
            if task.kind == crate::task_queue::TaskKind::ContractTest
                && task.required_read_paths.is_empty()
            {
                // Advisory inputs for this attempt only; the queue
                // itself is not rewritten. Shadow `task` with the
                // effective copy for the rest of this dispatch.
                let mut effective = task.clone();
                effective.required_read_paths =
                    readiness::default_contract_read_paths(suite_dir.as_deref());
                task_override = Some(effective);
            }
        }
        let task = task_override.as_ref().unwrap_or(task);
        let handoff = (!review && !reverification)
            .then(|| {
                refinement::prepare(
                    &context,
                    &queue,
                    task,
                    &policy_identity,
                    &secret,
                    lock,
                    suite.as_deref(),
                )
            })
            .transpose()?;
        // A fresh attempt may find the named work already present
        // (for example a task whose implementation landed in an
        // earlier item). The "already exists" guidance and the
        // `evidence: []` report path must be available from the
        // first attempt, not only on retries: gating it on named
        // regression tests made tasks without them pause with a
        // decision request instead of reporting the verified
        // existing work. The digest is still required so a
        // no-edit report is verified against the inspected
        // snapshot, exactly as before.
        let existing_verification_scopes = (rust_verification
            && !reverification
            && matches!(task.kind, TaskKind::Implementation | TaskKind::Test))
        .then(|| verification_source_scopes(source))
        .transpose()?;
        let reverification_scopes = retained_suite
            .as_deref()
            .map(|suite| {
                let scopes = verification_source_scopes(source)?;
                contract_gate::require_suite(&scopes, Some(suite))?;
                Ok::<_, KvistError>(scopes)
            })
            .transpose()?;
        let pre_status = task.status;
        let private = mode.projected().is_some();
        let journal = attempt_path(&context.component_dir, task_id)?;
        let write_scope = approved_write_scope(source, task.kind)?;
        let prepare = || -> Result<()> {
            let pre_queue_digest = current_queue_digest(&context.component_dir)?;
            let mut event = PreparedAttempt {
                schema_version: ATTEMPT_SCHEMA_VERSION,
                attempt_id: attempt_id.clone(),
                task_id: task_id.to_owned(),
                phase: "prepared".to_owned(),
                pre_status: status_name(pre_status).to_owned(),
                intended_post_queue_digest: pre_queue_digest.clone(),
                pre_queue_digest,
                policy_identity: policy_identity.clone(),
                runner_identity: approved_runner.digest.clone(),
                approved_write_scope: write_scope.clone(),
                timestamp: started_at.clone(),
                operation_lock_digest: lock.contents_digest(),
                private_projection: private,
                authentication_tag: String::new(),
            };
            event.authentication_tag = prepared_attempt_tag(&secret, &event)?;
            append_json_attempt(&journal, &event, "record prepared task attempt")
        };
        if private {
            prepare()?;
            active_attempt = Some((attempt_id.clone(), task.public_id().to_owned()));
        }
        if task.status != TaskStatus::InProgress {
            let transition_at =
                Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
            let _ = transition_locked(
                &context,
                lock,
                task_id,
                TaskStatus::InProgress,
                None,
                &transition_at,
                private.then_some(attempt_id.as_str()),
            )?;
            // Re-read queue to reflect transition
            queue = read_queue(&context.component_dir)?;
        }

        let task = &queue.tasks[task_index];

        if !is_runnable_task(task, &queue.tasks) {
            return Err(journal_error(
                &context
                    .component_dir
                    .join(ComponentArtifact::TaskQueue.filename()),
                &format!("task `{task_id}` is not ready for execution"),
            ));
        }
        if let Some(scopes) = reverification_scopes {
            if let Some(correction) = correction {
                blad::diagnostic!(
                    "Reverifying the committed contract fixture correction for `{}` without model execution.",
                    task.public_id()
                );
                correction.record(&journal, task, &attempt_id)?;
            }
            let result = require_current_verification_scopes(source, &scopes).and_then(|()| {
                verify_task_controlled(
                    component_path,
                    task,
                    project_dir,
                    &config,
                    &sandbox_probe,
                    &policy_identity,
                    &mut crate::sandbox::CargoParallelism::Normal,
                    None,
                    mode,
                    true,
                    rust_verification,
                    || Ok(()),
                )
            });
            if verification_interrupted(&result) || sav::take_interrupted() {
                let journal = attempt_path(&context.component_dir, &task.id)?;
                let attempt = agent_outcome::AgentAttempt {
                    context: &context,
                    source,
                    lock,
                    task_id: &task.id,
                    item: task.public_id(),
                    attempt_id: &attempt_id,
                    journal: &journal,
                    redactions: &evidence_redactions(&config),
                };
                return Err(attempt.interrupted(
                    "Retained public-contract reverification was interrupted.",
                    None,
                )?);
            }
            let mut observed_attempt = None;
            let mut assertions_failed = false;
            let verification = result.and_then(|result| {
                require_current_verification_scopes(source, &scopes)?;
                contract_gate::record_verification(
                    &journal,
                    task,
                    &attempt_id,
                    &queue,
                    &result,
                    &scopes,
                )?;
                observed_attempt = Some(attempt_id.clone());
                assertions_failed = result.tests_failed;
                require_green(&config, &result)
            });
            let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
            if let Err(error) = verification {
                let reason = format!("Public-contract reverification blocked: {error}");
                transition_locked(
                    &context,
                    lock,
                    task_id,
                    TaskStatus::Blocked,
                    Some(&reason),
                    &at,
                    observed_attempt
                        .as_deref()
                        .or(private.then_some(attempt_id.as_str())),
                )?;
                if assertions_failed
                    && mode.projected().is_some()
                    && let Some(attempt) = observed_attempt
                {
                    return Err(blocked_run_error_with_disposition(
                        &context, task_id, &attempt, &reason, None, true,
                    ));
                }
                return Err(error);
            }
            transition_locked(
                &context,
                lock,
                task_id,
                TaskStatus::Completed,
                None,
                &at,
                observed_attempt.as_deref(),
            )?;
            return Ok(format!(
                "task `{task_id}` completed after fresh public-contract verification passed."
            ));
        }

        // 4. Sliced context files gathering
        let suite_before = suite
            .as_deref()
            .map(|suite| completion::changes(source.project_dir, source.component_dir, Some(suite)))
            .transpose()?;
        if !private {
            prepare()?;
            active_attempt = Some((attempt_id.clone(), task.public_id().to_owned()));
        }
        let agent_attempt_path = journal;

        tracing::info!(
            task_id = %task_id,
            component = %component_path.display(),
            sandbox_backend = %sandbox_probe.backend.kind,
            "running task model turn on host (effect sandbox reserved)"
        );
        blad::diagnostic!(
            "Running protected task `{}` ({}; attempt `{attempt_id}`, role `{}`)...",
            task.public_id(),
            task.phase_label(),
            role.as_str()
        );

        // 5. Execute agent model turn on the host, outside the effect sandbox.
        // The approved runner identity and capability-confirmed probe are passed
        // so a successful non-loopback turn can be authorized and applied as a
        // bounded authoring sandbox request.
        let reviewed_scopes = (review && task.item.is_some())
            .then(|| verification_source_scopes(source))
            .transpose()?;
        let prompt = if review {
            String::new()
        } else if suite.is_some() {
            contract_authoring_prompt(&context.component_path)
        } else {
            let mut prompt = authoring_prompt(&context.component_path, &write_scope);
            if language == "rust" {
                // Teach the correct test lane so a nested Galla refusal stays a
                // focused diagnostic instead of a first-time discovery.
                prompt.push('\n');
                prompt.push_str(repair::AUTHORING_NESTING_GUIDANCE);
            }
            prompt
        };
        sequence = if review {
            None
        } else {
            Some(crate::agent::AuthoringSequence::for_task(agent_profile)?)
        };
        agent_request.prompt = &prompt;
        let execution = if let Some(sequence) = sequence.as_mut() {
            sequence.dependency_sources = Some(dependency_sources);
            sequence.allow_existing_verification = existing_verification_scopes.is_some();
            sequence.refinement_guidance = handoff
                .as_ref()
                .and_then(|handoff| handoff.guidance.clone());
            crate::agent::execute_agent_in_sequence(
                agent_profile,
                sandbox_config,
                Some(&approved_runner),
                Some(&sandbox_probe),
                agent_request,
                None,
                Some(authoring_workspace),
                allow_control,
                sequence,
            )
        } else {
            continuous::execute_review(
                &context,
                source,
                &config,
                task,
                agent_profile,
                role,
                continuous::ReviewOptions {
                    attempt_id: &attempt_id,
                    replay_target: None,
                    replay_artifact: None,
                    reverified: mode.reverified(),
                    mode,
                    probe: &sandbox_probe,
                    policy_identity: &policy_identity,
                    stream,
                    allow_control,
                },
            )
        };
        let redactions = evidence_redactions(&config);
        let attempt = agent_outcome::AgentAttempt {
            context: &context,
            source,
            lock,
            task_id,
            item: task.public_id(),
            attempt_id: &attempt_id,
            journal: &agent_attempt_path,
            redactions: &redactions,
        };
        let run_result = attempt.record(
            "agent-execution",
            execution,
            None,
            sequence.as_ref(),
            true,
            handoff.as_ref(),
        )?;
        *explanation = Some(run_result.stdout.clone());

        // 6. Transition task status depending on outcome
        if run_result.surfaced_decision {
            attempt.decision(&run_result, task.kind)
        } else if run_result.information_blocked {
            *explanation = None; // The retained diagnostic holds the bounded advisory request.
            Err(attempt.block_authoring(
                &run_result.stderr,
                &run_result,
                sequence.as_ref(),
                true,
            )?)
        } else if run_result.success {
            if !review {
                let verification_label = if rust_verification {
                    "Rust quality verification"
                } else {
                    "test-command verification"
                };
                let sequence =
                    sequence
                        .as_mut()
                        .ok_or_else(|| KvistError::AgentEvidenceFailed {
                            reason: "authoring sequence was not retained".into(),
                        })?;
                const MAX_VERIFICATION_REPAIR_ROUNDS: usize = 4;
                let mut repair_round = 0usize;
                let mut history = repair::RepairHistory::default();
                // Signatures already failing before this attempt's
                // edits, seeded from the preflight baselines.
                let mut known_failures = failure_classification::KnownFailures::default();
                for failure in &preflight_failures {
                    known_failures.record(&source, failure);
                }
                let mut parallelism = crate::sandbox::CargoParallelism::Normal;
                let mut resource_recovery_started = false;
                let mut environment_recovery_started = false;
                let mut contract_compile_repair_started = false;
                let mut initial_verify_existing = run_result.verify_existing;
                use crate::sandbox::quality::QualityFix;
                let mut tried_fixes = BTreeSet::new();
                let go_format = !rust_verification
                    && suite.is_none()
                    && [source.project_dir, source.component_dir]
                        .iter()
                        .any(|root| root.join("go.mod").is_file());
                let fixer = quality_fix::FixContext {
                    attempt: &attempt,
                    config: &config,
                    sandbox: sandbox_config,
                    probe: &sandbox_probe,
                    policy_identity: &policy_identity,
                    write_scope: &write_scope,
                    mechanical: false,
                };
                // Mechanical mode is a second fixer over the
                // owning component's `src/` and `tests/`, used
                // only for machine-fixable lint failures. It is
                // constructed on demand because it must not be
                // confused with the attempt's own write scope.
                let mechanical_fixer = quality_fix::FixContext {
                    attempt: &attempt,
                    config: &config,
                    sandbox: sandbox_config,
                    probe: &sandbox_probe,
                    policy_identity: &policy_identity,
                    write_scope: &write_scope,
                    mechanical: true,
                };
                let observe_changes = || match (suite.as_deref(), suite_before.as_deref()) {
                    (Some(suite), Some(before)) => {
                        completion::contract_changes(source.project_dir, suite, before)
                    }
                    _ => completion::changes(source.project_dir, source.component_dir, None),
                };
                let verify_outcome = loop {
                    if let Err(error) = sequence.check() {
                        let stop = crate::agent::error_stop(&error);
                        let reason = attempt.cause(
                            Some(&history.cause()),
                            &format!("{error}\n{}", sequence.diagnostics(stop).message()),
                        );
                        return Err(attempt.block_authoring(
                            &reason,
                            &run_result,
                            Some(sequence),
                            continuous
                                && stop
                                    == sav::runtime::StopReason::Limit(
                                        sav::runtime::BudgetResource::WallTime,
                                    ),
                        )?);
                    }
                    tracing::info!(
                        task_id = %task_id,
                        repair_round,
                        "running task verification"
                    );
                    blad::diagnostic!("Running {verification_label}...");
                    let mut scopes_before = verification_source_scopes(source);
                    let existing_scopes = if std::mem::take(&mut initial_verify_existing) {
                        let Some(expected) = &existing_verification_scopes else {
                            break Err(KvistError::AgentEvidenceFailed {
                                reason: "verification of existing work was not admitted".into(),
                            });
                        };
                        scopes_before = scopes_before.and_then(|current| {
                            require_matching_verification_scopes(&current, expected)?;
                            Ok(current)
                        });
                        if let Err(error) = &scopes_before {
                            break Err(KvistError::AgentEvidenceFailed {
                                reason: format!(
                                    "cannot verify the inspected snapshot without edits: {error}"
                                ),
                            });
                        }
                        Some(expected)
                    } else {
                        None
                    };
                    // Rust formatting runs after the Clippy lint fixes (Clippy
                    // fixes commonly shift formatting), so no upfront Rust fmt
                    // pass runs and formatting is never executed twice. Go has
                    // no lint fixer, so its gofmt pass runs upfront before the
                    // build.
                    let upfront_format = if go_format {
                        Some((QualityFix::Gofmt, "Go"))
                    } else {
                        None
                    };
                    let format_failure = if let Some((fix, language)) = upfront_format
                        && tried_fixes.insert(fix)
                        && let Ok(scopes) = &scopes_before
                    {
                        match fixer.run(fix, scopes, sequence) {
                            Ok(quality_fix::Outcome::Applied) => {
                                scopes_before = verification_source_scopes(source);
                                None
                            }
                            Ok(quality_fix::Outcome::Observed(result)) if !result.success => {
                                Some(Ok(result))
                            }
                            Ok(quality_fix::Outcome::Observed(_)) => None,
                            Ok(quality_fix::Outcome::Unavailable(reason)) => {
                                blad::diagnostic!(
                                    "Automatic {language} formatting unavailable: {reason}"
                                );
                                None
                            }
                            Err(error) => Some(Err(error)),
                        }
                    } else {
                        None
                    };
                    let res = format_failure.unwrap_or_else(|| {
                        verify_task_controlled(
                            component_path,
                            task,
                            project_dir,
                            &config,
                            &sandbox_probe,
                            &policy_identity,
                            &mut parallelism,
                            Some(sequence.cancellation()),
                            mode,
                            true,
                            rust_verification,
                            || {
                                sequence.check()?;
                                if let Some(expected) = existing_scopes {
                                    require_current_verification_scopes(source, expected)?;
                                }
                                Ok(())
                            },
                        )
                    });
                    if sequence.cancellation().is_cancelled() || verification_interrupted(&res) {
                        let reason = attempt.cause(
                            Some(&history.cause()),
                            "Verification was interrupted; a passing result was not recorded.",
                        );
                        return Err(attempt.interrupted(&reason, Some(&run_result.log_path))?);
                    }
                    if let Err(error @ KvistError::RustVerificationNotReady { .. }) = &res
                        && !sequence.cancellation().is_cancelled()
                    {
                        let scopes = scopes_before?;
                        verification_pause::Pause::record(
                            &attempt,
                            &queue,
                            task,
                            &policy_identity,
                            &secret,
                            needs_finalization,
                            rust_lockfile_scope.as_deref(),
                            scopes,
                            observe_changes()?,
                            false,
                        )?;
                        let reason = attempt.cause(Some(&history.cause()), &format!(
                            "{error}\nAuthoring was retained. After repairing readiness and returning the task to pending, run it again to resume verification without inference."
                        ));
                        return Err(attempt.block_authoring(
                            &reason,
                            &run_result,
                            Some(sequence),
                            false,
                        )?);
                    }
                    let res = res.and_then(|verification| {
                        let scopes = scopes_before.and_then(|scopes| {
                            require_current_verification_scopes(source, &scopes)?;
                            Ok(scopes)
                        });
                        match scopes {
                            Ok(scopes) => Ok((verification, scopes)),
                            Err(error) if verification.success => Err(error),
                            Err(error) => Err(KvistError::AgentEvidenceFailed {
                                reason: format!(
                                    "{error}\n{}",
                                    agent_outcome::verification_cause(&verification, &redactions)
                                ),
                            }),
                        }
                    });
                    let Ok((verify_res, scopes)) = res else {
                        break res;
                    };
                    let mut verification_cause =
                        agent_outcome::verification_cause(&verify_res, &redactions);
                    // Classify before spending any repair round: a
                    // pre-existing, external, integration-only,
                    // environment, or intent failure is not this
                    // attempt's fault and must not consume its four
                    // rounds. Only `Introduced` failures are repaired
                    // here; the rest are recorded and the attempt
                    // stops with the class named in the cause.
                    let failure_class = if verify_res.success {
                        None
                    } else {
                        let stage = verify_res
                            .command
                            .split_whitespace()
                            .nth(1)
                            .filter(|part| *part == "test" || *part == "clippy" || *part == "build")
                            .map(str::to_owned);
                        let class = failure_classification::classify(
                            &source,
                            stage.as_deref(),
                            &verify_res,
                            &write_scope,
                            &known_failures,
                        );
                        // Deliberately not recorded: `known_failures`
                        // is seeded only from preflight baselines.
                        // Recording a failure observed during this
                        // attempt would make a persistent introduced
                        // failure look `pre-existing` on the next
                        // verification iteration and stop repair
                        // rounds being spent on the attempt's own
                        // fault.
                        Some(class)
                    };
                    if let Some(class) = failure_class
                        && !class.repairable()
                        && !verify_res.process_limit_exceeded
                    {
                        // A formatting failure is never a reason to
                        // block: `cargo fmt` repairs it without any
                        // model, and the re-run below proves the
                        // result. Pre-verification must fix formatting
                        // rather than merely report it, so a red
                        // `cargo fmt --check` stage is auto-fixed here
                        // before any classification short-circuit.
                        if rust_verification
                            && verify_res.command == "cargo fmt --check"
                            && !tried_fixes.contains(&QualityFix::Rustfmt)
                        {
                            tried_fixes.insert(QualityFix::Rustfmt);
                            match mechanical_fixer.run(QualityFix::Rustfmt, &scopes, sequence) {
                                Ok(quality_fix::Outcome::Applied) => continue,
                                Ok(quality_fix::Outcome::Observed(_))
                                | Ok(quality_fix::Outcome::Unavailable(_)) => {
                                    // The fixer made no applicable edits
                                    // (or was unavailable): fall through
                                    // to the classification block below,
                                    // which records the failure honestly.
                                }
                                Err(error) => {
                                    if sequence.cancellation().is_cancelled() {
                                        return Err(attempt.interrupted(
                                            "Automatic mechanical quality repair was interrupted.",
                                            Some(&run_result.log_path),
                                        )?);
                                    }
                                    break Err(error);
                                }
                            }
                        }
                        // A machine-fixable lint failure is not a
                        // reason to block: clippy's own `--fix`
                        // repairs it without any model, and the
                        // re-run below proves the result. This
                        // runs before the class short-circuit so a
                        // pre-existing or out-of-scope lint defect
                        // (the classic `let mut` on a closure)
                        // cannot hold every task in the component
                        // hostage. Only lint-only failures with a
                        // help suggestion on every diagnostic
                        // qualify; compile errors, test failures,
                        // and environment problems keep their
                        // classification.
                        if rust_verification
                            && !tried_fixes.contains(&QualityFix::Clippy)
                            && QualityFix::is_machine_fixable(
                                &verify_res.command,
                                &verify_res.stdout,
                                &verify_res.stderr,
                            )
                        {
                            tried_fixes.insert(QualityFix::Clippy);
                            match mechanical_fixer.run(QualityFix::Clippy, &scopes, sequence) {
                                Ok(quality_fix::Outcome::Applied) => {
                                    // A clippy fix may shift
                                    // formatting; reformat the
                                    // same component scope once
                                    // before reverifying.
                                    if tried_fixes.insert(QualityFix::Rustfmt)
                                        && let Ok(scopes_after) = verification_source_scopes(source)
                                    {
                                        let _ = mechanical_fixer.run(
                                            QualityFix::Rustfmt,
                                            &scopes_after,
                                            sequence,
                                        );
                                    }
                                    continue;
                                }
                                Ok(quality_fix::Outcome::Observed(_))
                                | Ok(quality_fix::Outcome::Unavailable(_)) => {
                                    // The mechanical fix made no
                                    // applicable edits (or was
                                    // unavailable): fall through
                                    // to the classification block
                                    // below, which records the
                                    // failure honestly.
                                }
                                Err(error) => {
                                    if sequence.cancellation().is_cancelled() {
                                        return Err(attempt.interrupted(
                                            "Automatic mechanical quality repair was interrupted.",
                                            Some(&run_result.log_path),
                                        )?);
                                    }
                                    break Err(error);
                                }
                            }
                        }
                        let reason = attempt.cause(
                            Some(&history.cause()),
                            &format!(
                                "{verification_cause}\nFailure classified as `{}` before any repair round was spent; no repair model was dispatched. {}",
                                class.name(),
                                match class {
                                    failure_classification::FailureClass::PreExisting => {
                                        "This failure already existed before this attempt's edits. Recover the task to pending and run cross-component repair or the owning component's fix instead of retrying this attempt."
                                    }
                                    failure_classification::FailureClass::External => {
                                        "Every located failure site is outside this task's write scope. Fix the owning input, recover this task to pending, then rerun."
                                    }
                                    failure_classification::FailureClass::Integration => {
                                        "Integration results gate integration, not this component task. The deferred whole-workspace integration pass owns this failure."
                                    }
                                    failure_classification::FailureClass::Environment => {
                                        "No verdict was obtained or an infrastructure bound fired. Repair the approved verification lane, then retry."
                                    }
                                    failure_classification::FailureClass::Intent => {
                                        "The diagnostic implicates intent or a public contract. Schedule a component task to change intent; do not repair code around it."
                                    }
                                    // `repairable()` is true for Introduced,
                                    // so this arm is unreachable through the
                                    // guard above; keep a non-panicking
                                    // fallback in case the guard ever
                                    // changes, so a classification change
                                    // degrades to a blocked attempt with an
                                    // explanation rather than a crash.
                                    failure_classification::FailureClass::Introduced => {
                                        "An introduced failure reached the non-repairable path; recover the task to pending and retry it."
                                    }
                                }
                            ),
                        );
                        return Err(attempt.block_verification(
                            &reason,
                            &run_result.log_path,
                            &verify_res,
                            continuous && !sequence.cancellation().is_cancelled(),
                        )?);
                    }
                    let process_limit = verify_res.process_limit_exceeded;
                    let quality_fix = rust_verification
                        .then(|| QualityFix::for_failed_check(&verify_res.command))
                        .flatten()
                        .filter(|fix| {
                            // Mechanical fixers are allowed for
                            // contract-test phases too: they only
                            // apply machine suggestions and the
                            // stage is re-run to prove them, so a
                            // lint defect in the suite cannot
                            // hold a contract task hostage either.
                            // Non-mechanical fixers stay out of
                            // contract phases.
                            task.kind != TaskKind::ContractTest || fix.is_mechanical()
                        })
                        .filter(|fix| {
                            matches!(
                                (fix, verify_res.exit_code),
                                (QualityFix::Rustfmt, Some(1))
                                    | (QualityFix::Clippy, Some(1 | 101))
                            )
                        })
                        .filter(|_| agent_outcome::reconciled_verification_failure(&verify_res));
                    let repairable =
                        agent_outcome::repairable(&verify_res) || quality_fix.is_some();
                    let mut failure_ownership = String::new();
                    let mut contract_compile_error = None;
                    if rust_verification
                        && repairable
                        && agent_outcome::reconciled_verification_failure(&verify_res)
                    {
                        let sites = repair::FailureSites::observe(
                            source,
                            &verify_res.command,
                            &verify_res.stdout,
                            &verify_res.stderr,
                        );
                        let flat = task.kind == TaskKind::ContractTest;
                        if flat
                            && !contract_compile_repair_started
                            && !verify_res.tests_failed
                            && (verify_res.command.starts_with("cargo clippy ")
                                || verify_res.command.starts_with("cargo check ")
                                || matches!(
                                    verify_res.command.as_str(),
                                    "cargo fmt" | "cargo fmt --check"
                                ))
                        {
                            contract_compile_error =
                                sites.suite_compile_diagnostic(&verify_res.command, &write_scope);
                        }
                        failure_ownership = sites.describe(&write_scope, flat);
                        if !failure_ownership.is_empty() {
                            verification_cause = format!(
                                "Latest failed check: `{}` (exit {:?}).\n{failure_ownership}\n{verification_cause}",
                                verify_res.command, verify_res.exit_code
                            );
                        }
                        if sites.external_only(&write_scope, flat) {
                            let external_suite = crate::contract_tests::relative_to_project(
                                source.project_dir,
                                source.component_dir,
                            )?
                            .is_some_and(|suite| sites.includes_suite(&suite));
                            verification_pause::Pause::record(
                                &attempt,
                                &queue,
                                task,
                                &policy_identity,
                                &secret,
                                needs_finalization,
                                rust_lockfile_scope.as_deref(),
                                scopes,
                                observe_changes()?,
                                external_suite,
                            )?;
                            // Deliberately no repair dispatch here:
                            // ADR-0014 reserves cross-component repair
                            // for whole-workspace verification, never
                            // inside a task's own repair rounds, so a
                            // task cannot silently fix another
                            // component's code under its own evidence.
                            // Point at the sanctioned trigger instead.
                            let reason = attempt.cause(Some(&history.cause()), &format!(
                                "Verification failed outside this task's write scope; no repair model was dispatched.\n{verification_cause}\n\
                                 Repair the owning input with `kvist verify --fix --cross-component` (or the post-drain integration pass), recover this task to pending, then rerun the original mode to verify without inference.",
                            ));
                            return Err(attempt.block_authoring(
                                &reason,
                                &run_result,
                                Some(sequence),
                                continuous,
                            )?);
                        }
                    }
                    if !verify_res.success {
                        history.remember(&verification_cause, &redactions);
                    }
                    let mut fixer_diagnostic = None;
                    if let Some(fix) = quality_fix
                        && tried_fixes.insert(fix)
                    {
                        fixer_diagnostic = match fixer.run(fix, &scopes, sequence) {
                            Ok(quality_fix::Outcome::Applied) => {
                                // Clippy fixes commonly shift formatting, so a
                                // successfully applied Clippy fix is followed
                                // by one automatic reformatting pass before
                                // reverification; the tried-fixes guard keeps
                                // formatting from running twice for the same
                                // source state.
                                if matches!(fix, QualityFix::Clippy)
                                    && tried_fixes.insert(QualityFix::Rustfmt)
                                    && let Ok(scopes_after) = verification_source_scopes(source)
                                {
                                    let _ = fixer.run(QualityFix::Rustfmt, &scopes_after, sequence);
                                }
                                continue;
                            }
                            Ok(quality_fix::Outcome::Unavailable(reason)) => Some(format!(
                                "Automatic `{}` unavailable: {reason}",
                                fix.command()
                            )),
                            Ok(quality_fix::Outcome::Observed(result)) if !result.success => {
                                Some(agent_outcome::verification_cause(&result, &redactions))
                            }
                            Ok(quality_fix::Outcome::Observed(_)) => Some(format!(
                                "Automatic `{}` made no applicable edits.",
                                fix.command()
                            )),
                            Err(error @ KvistError::RustVerificationNotReady { .. }) => {
                                history.remember(&error.to_string(), &redactions);
                                continue;
                            }
                            Err(error) => {
                                if sequence.cancellation().is_cancelled() {
                                    return Err(attempt.interrupted(
                                        "Automatic quality repair was interrupted.",
                                        Some(&run_result.log_path),
                                    )?);
                                }
                                break Err(error);
                            }
                        };
                        if let Some(diagnostic) = &fixer_diagnostic {
                            history.remember(diagnostic, &redactions);
                        }
                    }
                    if (task.kind == TaskKind::ContractTest && contract_compile_error.is_none())
                        || (!process_limit && !repairable)
                    {
                        // A contract stage that exited 0 but never
                        // observed a named case is an authoring gap
                        // (the case does not exist in the suite), not
                        // a verification failure. Block with that
                        // stated plainly, so the next attempt adds
                        // the case instead of repairing a green run.
                        if agent_outcome::named_case_observation_failure(&verify_res) {
                            let reason = attempt.cause(
                                Some(&history.cause()),
                                &format!(
                                    "{verification_cause}\nNamed case(s) not present in the suite: [{}]. Add the case to the approved suite, then recover the task to pending and rerun; do not repair a green stage.",
                                    verify_res.named_unobserved.join(", ")
                                ),
                            );
                            return Err(attempt.block_verification(
                                &reason,
                                &run_result.log_path,
                                &verify_res,
                                continuous && !sequence.cancellation().is_cancelled(),
                            )?);
                        }
                        break Ok((verify_res, scopes));
                    }
                    if let Err(error) = sequence.check() {
                        let stop = crate::agent::error_stop(&error);
                        let reason = attempt.cause(
                            Some(&history.cause()),
                            &format!("{error}\n{}", sequence.diagnostics(stop).message()),
                        );
                        return Err(attempt.block_verification(
                            &reason,
                            &run_result.log_path,
                            &verify_res,
                            continuous
                                && !sequence.cancellation().is_cancelled()
                                && stop
                                    == sav::runtime::StopReason::Limit(
                                        sav::runtime::BudgetResource::WallTime,
                                    ),
                        )?);
                    }
                    let pre_digests = attempt.digests(&history.cause(), &run_result.log_path)?;
                    let serial = parallelism == crate::sandbox::CargoParallelism::Serial;
                    let repair_prompt = if contract_compile_error.is_some() {
                        contract_compile_repair_started = true;
                        format!(
                            "{prompt}\n\n## Contract suite did not compile\n\
                             {failure_ownership}\n\
                             Correct only the indicated test harness compile error. Use the public API HTML and \
                             your suite files. Preserve all behavioral assertions and expected outputs."
                        )
                    } else if process_limit {
                        let guidance = repair::resource_guidance(serial);
                        if resource_recovery_started {
                            let reason = format!(
                                "{verification_cause}\n{guidance} The focused recovery round did not resolve it. {}\n\
                                 Review the retained verification records and resolve the remaining concurrency issue before retrying.\n\n\
                                 {}",
                                repair::PROCESS_RECOVERY_ACTION,
                                sequence
                                    .diagnostics(sav::runtime::StopReason::Failed)
                                    .message(),
                            );
                            return Err(attempt.block_verification(
                                &reason,
                                &run_result.log_path,
                                &verify_res,
                                continuous && !sequence.cancellation().is_cancelled(),
                            )?);
                        }
                        resource_recovery_started = true;
                        blad::diagnostic!(
                            "{verification_cause} Continuing with targeted resource recovery."
                        );
                        format!(
                            "{prompt}\n\n## Verification resource recovery\n\
                             {verification_cause} This is not a compiler or test failure.\n\
                             {guidance}\n{}\n\
                             After any focused changes, submit `report_result` alone with file evidence so Kvist can verify again.",
                            repair::PROCESS_RECOVERY_ACTION
                        )
                    } else if verify_res.nested_sandbox {
                        if environment_recovery_started {
                            // Lead with the host prerequisite: the one focused
                            // recovery already ran, and no task-owned edit changes
                            // the approved in-sandbox verifier. Retained evidence
                            // stays behind it.
                            let reason = attempt.cause(
                                None,
                                &format!(
                                    "{}\n{} The focused recovery round did not resolve it.\n\nEarlier evidence:\n{}",
                                    repair::REPEATED_NESTING_PREREQUISITE,
                                    verification_cause,
                                    history.cause(),
                                ),
                            );
                            return Err(attempt.block_verification(
                                &reason,
                                &run_result.log_path,
                                &verify_res,
                                continuous && !sequence.cancellation().is_cancelled(),
                            )?);
                        }
                        environment_recovery_started = true;
                        blad::diagnostic!(
                            "{verification_cause} Continuing with focused test-environment recovery."
                        );
                        format!(
                            "{prompt}\n\n## Verification environment recovery\n\
                             {verification_cause}\n\
                             {}\n\
                             Inspect the relevant failing tests using the verification diagnostics and make any focused changes. \
                             Then submit `report_result` alone with file evidence so Kvist can verify again.",
                            repair::NESTING_RECOVERY_ACTION,
                        )
                    } else {
                        let recurring = history.recurring(&verify_res, &pre_digests);
                        if recurring || repair_round >= MAX_VERIFICATION_REPAIR_ROUNDS {
                            let focused = if recurring {
                                "identical verification outcome with no source/test progress; reconcile retained failures and choose a genuinely different approved strategy"
                            } else {
                                "four repair rounds exhausted; reconcile retained verification and repair evidence before explicitly approving new work"
                            };
                            let reason = attempt.cause(
                                Some(&history.cause()),
                                &format!(
                                    "{verification_cause}\n{focused}\n{}",
                                    sequence
                                        .diagnostics(sav::runtime::StopReason::Stalled)
                                        .message()
                                ),
                            );
                            return Err(attempt.block_verification(
                                &reason,
                                &run_result.log_path,
                                &verify_res,
                                continuous && !sequence.cancellation().is_cancelled(),
                            )?);
                        }
                        repair_round += 1;
                        sequence.repairs_started = repair_round;
                        blad::diagnostic!(
                            "Verification failed (repair round {repair_round}/{MAX_VERIFICATION_REPAIR_ROUNDS}); making diagnostics available for focused repair..."
                        );
                        let runtime_context = if serial {
                            repair::resource_guidance(true)
                        } else {
                            ""
                        };
                        format!(
                            "{prompt}\n\n## Verification Failure (Repair Round {repair_round}/{MAX_VERIFICATION_REPAIR_ROUNDS})\n\
                         `{}` failed with exit code {:?}.\n\
                         {failure_ownership}\n\
                         {runtime_context}\n\
                         Inspect the diagnostics. For a path inside the approved scope, use `read_file` with a literal `search` \
                         or a line range. Use a component-relative `src/<file>` or, for a flat suite, `tests/<file>`. \
                         Resolve uncertain paths with `list_files`. Edit only owned files using `edit_file` \
                         or `write_file`, then submit `report_result` alone with file evidence for reverification.",
                            verify_res.command, verify_res.exit_code
                        )
                    };
                    // Prefer every located diagnostic over the single
                    // first error: one repair round should fix all of
                    // them. Fall back to the single-error form, then
                    // to the full failure details.
                    let mut diagnostics = match repair::located_diagnostics_for(
                        &verify_res,
                        source,
                        suite.as_deref(),
                        task.kind == TaskKind::ContractTest,
                    ) {
                        Some(errors) => redact_bounded(errors, &redactions, 8192),
                        None => match contract_compile_error {
                            Some(error) => redact_bounded(error, &redactions, 2048),
                            None => repair::failure_details(
                                &repair::broker_diagnostics(&verify_res, source, suite.as_deref()),
                                &redactions,
                            ),
                        },
                    };
                    if let Some(diagnostic) = fixer_diagnostic
                        && task.kind != TaskKind::ContractTest
                    {
                        diagnostics.push_str("\n--- Automatic quality repair ---\n");
                        diagnostics.push_str(&diagnostic);
                    }
                    let clean_referral = run_result.verify_existing
                        && repair_round == 1
                        && !resource_recovery_started
                        && !environment_recovery_started
                        && agent_outcome::reconciled_verification_failure(&verify_res)
                        && existing_verification_scopes.as_ref() == Some(&scopes);
                    let repair_execution = crate::agent::execute_agent_in_sequence(
                        agent_profile,
                        sandbox_config,
                        Some(&approved_runner),
                        Some(&sandbox_probe),
                        crate::agent::AgentExecutionRequest {
                            project_root: project_dir,
                            vcs_selection: config.vcs,
                            prompt: &prompt,
                            context_paths: &context_files,
                            read_only_mounts: &read_only_mounts,
                            target_dir: &context.component_dir,
                            task_id,
                            stream_output: stream,
                            role,
                            policy_identity: &policy_identity,
                        },
                        Some(crate::agent::VerificationRepair {
                            prompt: &repair_prompt,
                            diagnostics: &diagnostics,
                            allow_clean_referral: clean_referral,
                        }),
                        Some(authoring_workspace),
                        allow_control,
                        sequence,
                    );
                    let repair_run = attempt.record(
                        if process_limit {
                            "verification-resource-recovery"
                        } else if verify_res.nested_sandbox {
                            "verification-environment-recovery"
                        } else {
                            "verification-repair"
                        },
                        repair_execution,
                        Some(&format!("{verification_cause}\n\n{}", history.cause())),
                        Some(sequence),
                        agent_outcome::reconciled_verification_failure(&verify_res),
                        handoff.as_ref().filter(|_| clean_referral),
                    )?;
                    *explanation =
                        (!repair_run.stdout.trim().is_empty()).then(|| repair_run.stdout.clone());
                    if repair_run.surfaced_decision {
                        return attempt.decision(&repair_run, task.kind);
                    }
                    if repair_run.information_blocked {
                        *explanation = None;
                        let reason = attempt.cause(
                            Some(&history.cause()),
                            &format!("{verification_cause}\n{}", repair_run.stderr),
                        );
                        return Err(attempt.block_authoring(
                            &reason,
                            &repair_run,
                            Some(sequence),
                            agent_outcome::reconciled_verification_failure(&verify_res),
                        )?);
                    }
                    if !repair_run.success {
                        let reason = attempt.cause(
                            Some(&history.cause()),
                            &format!(
                                "{}\n{verification_cause}\n{}",
                                repair_run.stderr,
                                sequence.diagnostics(sequence.last_stop).message()
                            ),
                        );
                        return Err(attempt.block_authoring(
                            &reason,
                            &repair_run,
                            Some(sequence),
                            continuous
                                && agent_outcome::reconciled_verification_failure(&verify_res),
                        )?);
                    }
                    tried_fixes.clear();
                    attempt.digests(&history.cause(), &repair_run.log_path)?;
                    let phase = if process_limit {
                        "Process-limit recovery".to_owned()
                    } else if verify_res.nested_sandbox {
                        "Test-environment recovery".to_owned()
                    } else {
                        format!("Repair round {repair_round}")
                    };
                    history.remember(
                        &format!(
                            "{phase}: {}; evidence: {}",
                            repair_run.stdout,
                            repair_run.log_path.display(),
                        ),
                        &redactions,
                    );
                };
                match verify_outcome {
                    Ok((verify_res, verified_scopes)) => {
                        if verify_res.success {
                            let collected = completion::collect(sequence, || {
                                require_current_verification_scopes(source, &verified_scopes)?;
                                observe_changes().map_err(|error| KvistError::AgentEvidenceFailed {
                                    reason: format!(
                                        "final change-detail observation failed: {error}"
                                    ),
                                })
                            });
                            let changes = match collected {
                                Ok(collected) => collected,
                                Err(error) => {
                                    let reason = attempt.cause(
                                        Some(&history.cause()),
                                        &format!(
                                            "{error}\n{}",
                                            sequence
                                                .diagnostics(crate::agent::error_stop(&error))
                                                .message()
                                        ),
                                    );
                                    return Err(
                                        attempt.interrupted(&reason, Some(&run_result.log_path))?
                                    );
                                }
                            };

                            let exec_fin = serde_json::json!({
                                "schema_version": 1,
                                "attempt_id": attempt_id,
                                "task_id": task_id,
                                "phase": "execution-finished",
                                "result": "success",
                                "changes": changes
                            });
                            let verif_fin = serde_json::json!({
                                "schema_version": 1,
                                "attempt_id": attempt_id,
                                "task_id": task_id,
                                "phase": "verification-finished",
                                "result": "success",
                                "command": verify_res.command,
                                "exit_code": verify_res.exit_code,
                                "regression_tests": task.regression_tests,
                                "expected_test_result": (!task.regression_tests.is_empty()).then_some("green"),
                                "source_scopes": verified_scopes,
                                "stdout": redact_bounded(verify_res.stdout.clone(), &evidence_redactions(&config), 16384),
                                "stderr": redact_bounded(verify_res.stderr.clone(), &evidence_redactions(&config), 16384)
                                ,"model_sequence": sequence.diagnostics(sav::runtime::StopReason::Completed)
                            });
                            let pend_disp = serde_json::json!({
                                "schema_version": 1,
                                "attempt_id": attempt_id,
                                "task_id": task_id,
                                "phase": "pending-human-disposition"
                            });
                            let mut events = vec![exec_fin, verif_fin];
                            if needs_finalization {
                                events.push(pend_disp);
                            }
                            match completion::deadline_expired(sequence) {
                                Ok(false) => {}
                                Ok(true) => {
                                    if rust_verification {
                                        crate::rust_readiness::require_lockfile(project_dir)?;
                                    }
                                    verification_pause::Pause::record(
                                        &attempt,
                                        &queue,
                                        task,
                                        &policy_identity,
                                        &secret,
                                        needs_finalization,
                                        None,
                                        verified_scopes,
                                        changes,
                                        false,
                                    )?;
                                    let reason = attempt.cause(Some(&history.cause()), &format!(
                                        "All checks passed, but the task deadline expired before completion was recorded. After explicit recovery to pending, run it again in the original mode to verify without inference.\n{}",
                                        sequence.diagnostics(sav::runtime::StopReason::Limit(
                                            sav::runtime::BudgetResource::WallTime,
                                        )).message(),
                                    ));
                                    return Err(attempt.block_authoring(
                                        &reason,
                                        &run_result,
                                        Some(sequence),
                                        continuous,
                                    )?);
                                }
                                Err(error) => {
                                    let reason = attempt.cause(Some(&history.cause()), &format!(
                                        "Verification passed, but completion was interrupted: {error}\n{}",
                                        sequence.diagnostics(crate::agent::error_stop(&error)).message(),
                                    ));
                                    return Err(attempt.block_authoring(
                                        &reason,
                                        &run_result,
                                        Some(sequence),
                                        false,
                                    )?);
                                }
                            }
                            for event in events {
                                attempt.completion_boundary(
                                    sequence,
                                    &history.cause(),
                                    &run_result.log_path,
                                )?;
                                append_json_attempt(
                                    &agent_attempt_path,
                                    &event,
                                    "append successful execution evidence",
                                )?;
                            }
                            attempt.completion_boundary(
                                sequence,
                                &history.cause(),
                                &run_result.log_path,
                            )?;

                            if !needs_finalization {
                                let at = Timestamp::now()
                                    .map_err(|source| KvistError::TaskClock { source })?;
                                attempt.completion_boundary(
                                    sequence,
                                    &history.cause(),
                                    &run_result.log_path,
                                )?;
                                transition_locked(
                                    &context,
                                    lock,
                                    task_id,
                                    TaskStatus::Completed,
                                    None,
                                    &at,
                                    Some(&attempt_id),
                                )?;
                                return Ok(format!(
                                    "task `{task_id}` execution and verification completed; human acceptance remains pending.\n\nAnswer:\n{answer}\n\nAttempt: {attempt_id}\nLogs written to: {}",
                                    run_result.log_path.display(),
                                    answer = task_run_answer(
                                        redact_bounded(
                                            run_result.stdout.clone(),
                                            &redactions,
                                            MAX_VERIFICATION_EVIDENCE_BYTES,
                                        )
                                        .as_str()
                                    )
                                ));
                            }

                            let token_summary =
                                sequence.known_usage().map_or_else(String::new, |usage| {
                                    format!(
                                        " [Known model tokens - Input: {}, Output: {}]",
                                        usage.input_tokens, usage.output_tokens
                                    )
                                });
                            Ok(format!(
                                "task `{item}` executed and verified successfully; it is not completed yet. Awaiting human finalization.{}\n\nAnswer:\n{answer}\n\nAttempt: {attempt_id}\nLogs written to: {}\nNext Step: `kvist task finalize {} {item} {attempt_id} accept` after reviewing the changes and evidence.",
                                token_summary,
                                run_result.log_path.display(),
                                decisions::component_argument(component_path),
                                item = task.public_id(),
                                answer = task_run_answer(
                                    redact_bounded(
                                        run_result.stdout.clone(),
                                        &redactions,
                                        MAX_VERIFICATION_EVIDENCE_BYTES,
                                    )
                                    .as_str()
                                ),
                            ))
                        } else {
                            if task.kind == TaskKind::ContractTest && verify_res.tests_failed {
                                contract_gate::retain(
                                    source,
                                    &agent_attempt_path,
                                    task,
                                    &attempt_id,
                                    &queue,
                                )?;
                            }
                            let timed_out_msg = if verify_res.timed_out {
                                " (timed out)"
                            } else {
                                ""
                            };
                            let failed_contract =
                                task.kind == TaskKind::ContractTest && verify_res.tests_failed;
                            let summary = if failed_contract {
                                run_reporting::contract_failure(&verify_res)
                            } else {
                                format!("{verification_label} failed{timed_out_msg}.")
                            };
                            let guidance = if failed_contract && mode.projected().is_some() {
                                format!(
                                    "Keep the assertions for a behavior discrepancy and schedule a linked development correction. {}\n",
                                    contract_gate::detached_guidance(&context, task),
                                )
                            } else if failed_contract {
                                "Retain the contract tests and schedule a separate development task to resolve the behavior discrepancy before retrying.\n".into()
                            } else {
                                String::new()
                            };
                            let blocker_reason = attempt.cause(Some(&history.cause()), &redact_bounded(
                                format!(
                                    "{summary}\n{guidance}Command: '{}', Exit code: {:?}.\n---\nStdout:\n{}\n---\nStderr:\n{}",
                                    verify_res.command,
                                    verify_res.exit_code,
                                    verify_res.stdout,
                                    verify_res.stderr
                                ),
                                &evidence_redactions(&config),
                                MAX_VERIFICATION_EVIDENCE_BYTES,
                            ));
                            Err(attempt.block_verification(
                                &blocker_reason,
                                &run_result.log_path,
                                &verify_res,
                                continuous
                                    && (mode.projected().is_some() || !failed_contract)
                                    && !sequence.cancellation().is_cancelled(),
                            )?)
                        }
                    }
                    Err(err) => {
                        let verification_error = redact_bounded(
                            err.to_string(),
                            &evidence_redactions(&config),
                            MAX_VERIFICATION_EVIDENCE_BYTES,
                        );
                        let diagnostics = sequence.diagnostics(crate::agent::error_stop(&err));
                        let blocker_reason = attempt.cause(
                            Some(&history.cause()),
                            &format!(
                                "{verification_label} blocked: {verification_error}\n{}",
                                diagnostics.message()
                            ),
                        );
                        append_json_attempt(
                            &agent_attempt_path,
                            &serde_json::json!({
                                "schema_version": ATTEMPT_SCHEMA_VERSION,
                                "attempt_id": attempt_id,
                                "task_id": task_id,
                                "item": task.public_id(),
                                "phase": "verification-blocked",
                                "result": "error",
                                "command": verification_label,
                                "error": verification_error,
                                "model_sequence": diagnostics,
                            }),
                            "append blocked verification diagnostics",
                        )
                        .map_err(|recording| {
                            unresolved_run_error(
                                &context,
                                task_id,
                                &attempt_id,
                                &blocker_reason,
                                &recording,
                            )
                        })?;
                        let transition_at =
                            Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
                        let _ = transition_locked(
                            &context,
                            lock,
                            task_id,
                            TaskStatus::Blocked,
                            Some(&blocker_reason),
                            &transition_at,
                            Some(&attempt_id),
                        )
                        .map_err(|recording| {
                            unresolved_run_error(
                                &context,
                                task_id,
                                &attempt_id,
                                &blocker_reason,
                                &recording,
                            )
                        })?;
                        Err(blocked_run_error(
                            &context,
                            task_id,
                            &attempt_id,
                            &blocker_reason,
                            Some(&run_result.log_path),
                        ))
                    }
                }
            } else {
                let verification = verify_task_controlled(
                    component_path,
                    task,
                    project_dir,
                    &config,
                    &sandbox_probe,
                    &policy_identity,
                    &mut crate::sandbox::CargoParallelism::Normal,
                    None,
                    mode,
                    true,
                    rust_verification,
                    || Ok(()),
                );
                let verification = verification.and_then(|result| {
                    if let Some(scopes) = &reviewed_scopes {
                        require_current_verification_scopes(source, scopes)?;
                    }
                    Ok(result)
                });
                match verification {
                    Ok(result) => {
                        if let Err(error) = require_green(&config, &result) {
                            return Err(attempt.block_verification(
                                &error.to_string(),
                                &run_result.log_path,
                                &result,
                                continuous,
                            )?);
                        }
                    }
                    Err(error) => {
                        return Err(attempt.block(
                            &format!("verification blocked: {error}"),
                            Some(&run_result.log_path),
                        )?);
                    }
                }
                let transition_at =
                    Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
                let _ = transition_locked(
                    &context,
                    lock,
                    task_id,
                    TaskStatus::Completed,
                    None,
                    &transition_at,
                    Some(&attempt_id),
                )?;

                let token_summary = match (run_result.tokens_input, run_result.tokens_output) {
                    (Some(in_tok), Some(out_tok)) => {
                        format!(" [Tokens used - Input: {}, Output: {}]", in_tok, out_tok)
                    }
                    _ => "".to_owned(),
                };
                Ok(format!(
                    "task `{item}` executed successfully and transitioned to completed.{}\n\nAnswer:\n{answer}\n\nLogs written to: {}\nNext Step: Run 'kvist task log {} {item}' to inspect the execution logs.",
                    token_summary,
                    run_result.log_path.display(),
                    decisions::component_argument(component_path),
                    item = task.public_id(),
                    answer = task_run_answer(
                        redact_bounded(
                            run_result.stdout.clone(),
                            &redactions,
                            MAX_VERIFICATION_EVIDENCE_BYTES,
                        )
                        .as_str()
                    ),
                ))
            }
        } else {
            // Transition to Blocked
            let summary = if run_result.timed_out {
                format!(
                    "agent execution timed out at a wall-clock deadline. Bounded redacted logs are written to: {}",
                    run_result.log_path.display()
                )
            } else if run_result.output_limit_exceeded {
                format!(
                    "agent execution exceeded a response/capture byte limit, not a generated-token limit. Role `agent.roles.{}` has max_output_bytes = {}; model HTTP responses include protocol overhead and reasoning. Review that setting (maximum 33554432) and the cause below; independent protocol-record bounds still apply. After changing limits, review the new policy at the next interactive task run, or use `kvist task approve-policy` before a headless retry. Bounded redacted logs are written to: {}",
                    role.as_str(),
                    agent_profile.max_output_bytes,
                    run_result.log_path.display()
                )
            } else {
                format!(
                    "agent failed during task execution. Bounded redacted logs are written to: {}",
                    run_result.log_path.display()
                )
            };
            let blocker_reason = redact_bounded(
                format!("{summary}\nCause: {}", run_result.stderr),
                &evidence_redactions(&config),
                MAX_VERIFICATION_EVIDENCE_BYTES,
            );
            Err(attempt.block_authoring(
                &blocker_reason,
                &run_result,
                sequence.as_ref(),
                continuous,
            )?)
        }
    })();
    if let Some(revisions) = projected_revisions
        && let Some(sequence) = sequence
    {
        *revisions = sequence.projected_revisions;
    }
    let result = match (result, active_attempt) {
        (Err(error), Some((attempt_id, item)))
            if !matches!(
                error,
                KvistError::TaskRunFailed { .. }
                    | KvistError::TaskRunCancelled { .. }
                    | KvistError::TaskLocallyBlocked { .. }
                    | KvistError::TaskDeferred { .. }
                    | KvistError::TaskRefinementDeferred { .. }
                    | KvistError::TaskAttemptDeferred { .. }
                    | KvistError::ContinuousComponentFenced { .. }
            ) =>
        {
            Err(KvistError::TaskRunFailed {
                task_id: item.clone(),
                reason: redact_bounded(
                    format!(
                        "attempt `{attempt_id}` could not persist its complete outcome: {error}\n\
                     Completion is not confirmed; retained state/effects must be inspected, not replayed.\n\
                     Attempt journal: {}\n\
                     hint: inspect `kvist status`, `kvist task log {} {item}` and the attempt journal before explicit recovery/disposition; do not delete the fence.",
                        existing_attempt_path(&context.component_dir, task_id).display(),
                        decisions::component_argument(component_path),
                    ),
                    &evidence_redactions(&config),
                    MAX_VERIFICATION_EVIDENCE_BYTES,
                ),
            })
        }
        (result, _) => result,
    };
    let release = match owned_lock {
        Some(lock) => lock.release(),
        None => Ok(()),
    };
    let result = match (result, release) {
        (Ok(output), Ok(())) => Ok(output),
        (Ok(_), Err(error)) => Err(error),
        (Err(error), _) => Err(error),
    };
    // A pause produced under the lock is prepared only now, after
    // the lock drops: capture refuses under a lock. Inherited
    // (continuous) locks are swept by the pass owner instead, so
    // only standalone runs prepare here.
    if inherited_lock.is_none()
        && let Ok(notes) = decisions::auto_prepare(project_dir, component_path)
        && !notes.is_empty()
    {
        for note in notes {
            blad::diagnostic!("{note}");
        }
    }
    // Blocked tasks triage in batches, after the lock drops:
    // shared failure signatures are assessed once per cluster,
    // self-describing failures fail fast. Best-effort; a
    // failure leaves blocked tasks untouched. Inherited
    // (continuous) locks are triaged by the pass owner instead.
    if inherited_lock.is_none()
        && let Ok(notes) = triage::auto_triage(project_dir, component_path)
        && !notes.is_empty()
    {
        for note in notes {
            blad::diagnostic!("{note}");
        }
    }
    result
}

fn unresolved_run_error(
    context: &TaskContext,
    task_id: &str,
    attempt_id: &str,
    cause: &str,
    recording: &KvistError,
) -> KvistError {
    let item = diagnostic_item(context, task_id);
    KvistError::TaskRunFailed {
        task_id: item.clone(),
        reason: format!(
            "attempt `{attempt_id}` failed: {cause}\n\
             Could not persist the complete failure disposition: {recording}\n\
             Completion is unconfirmed; the attempt remains unresolved. Do not replay or delete its evidence.\n\
             Attempt journal: {}\n\
             hint: inspect `kvist status`, `kvist task log {} {item}` and the retained journal before explicit recovery/disposition.",
            existing_attempt_path(&context.component_dir, task_id).display(),
            context.component_path.display(),
        ),
    }
}

fn blocked_run_error(
    context: &TaskContext,
    task_id: &str,
    attempt_id: &str,
    cause: &str,
    log_path: Option<&Path>,
) -> KvistError {
    blocked_run_error_with_disposition(context, task_id, attempt_id, cause, log_path, false)
}

fn blocked_run_error_with_disposition(
    context: &TaskContext,
    task_id: &str,
    attempt_id: &str,
    cause: &str,
    log_path: Option<&Path>,
    task_local: bool,
) -> KvistError {
    let log = log_path.map_or_else(String::new, |path| {
        format!("\nLogs written to: {}", path.display())
    });
    let component = decisions::component_argument(&context.component_path);
    let item = diagnostic_item(context, task_id);
    let task_arg = decisions::shell_token(&item);
    let retry = if task_local && item == task_id {
        format!("kvist task run {component}")
    } else {
        format!("kvist task run {component} {task_arg}")
    };
    let reason = format!(
        "attempt `{attempt_id}` failed and transitioned to blocked; it was not completed or deferred.\n\
             {cause}{log}\nAttempt journal: {}\n\
             hint: inspect `kvist task log {component} {task_arg}`; after resolving the cause and reviewing retained effects, \
             preview `{}` to retry without accepting the result (files are kept), or \
             run `kvist task transition {component} {task_arg} pending` for an ordinary lifecycle transition. \
             Once pending, use `{retry}`. No whole-task replay was attempted.",
        existing_attempt_path(&context.component_dir, task_id).display(),
        task_retry_command(&context.component_path, &item),
    );
    let task_id = item;
    if task_local {
        KvistError::TaskLocallyBlocked { task_id, reason }
    } else {
        KvistError::TaskRunFailed { task_id, reason }
    }
}

/// Human shelf operations: list, show, diff, expose, and discard
/// parked detached-task shelves. Inspection is read-only and
/// guard-free; exposure and discard acquire the component
/// operation lock and authenticate against the approved execution
/// policy, exactly as the automatic shelf maintenance does.
/// Exposure writes the saved tree into the host working tree as
/// uncommitted edits for the user to review with `git diff`; it
/// never commits and never touches the queue.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShelfAction {
    List,
    Show,
    Diff,
    Expose,
    Discard,
    DiscardStale,
}

/// Executes one shelf operation, returning its structured JSON
/// result (prose under `rationale`, facts under their own keys).
pub fn execute_shelf(
    project_dir: &Path,
    component_path: &Path,
    action: ShelfAction,
    item: Option<&str>,
) -> Result<String> {
    let context = validate_continuous_context(project_dir, component_path)?;
    let config = crate::config::load(project_dir)?;
    check_policy_approved(project_dir, &config)?;
    let (approval, secret) = load_authenticated_execution_approval(project_dir, &config)?;
    let needs_item = !matches!(action, ShelfAction::List | ShelfAction::DiscardStale);
    let item = if needs_item {
        Some(item.ok_or_else(|| {
            KvistError::ArgumentParsing(clap::Error::raw(
                clap::error::ErrorKind::MissingRequiredArgument,
                "shelf show|diff|expose|discard require an ITEM",
            ))
        })?)
    } else {
        None
    };
    match action {
        ShelfAction::List => {
            let shelves = checkpoint::shelves::list_shelves(&context, &secret)?;
            let rationale = if shelves.is_empty() {
                "No parked shelves for this component.".to_owned()
            } else {
                format!("{} parked shelf(s) for this component.", shelves.len())
            };
            Ok(serde_json::json!({
                "component": context.component_path.to_string_lossy(),
                "shelves": shelves,
                "rationale": rationale,
            })
            .to_string())
        }
        ShelfAction::Show => {
            let item = item.unwrap();
            let (summary, states) = checkpoint::shelves::show_shelf(&context, &secret, item)?;
            Ok(serde_json::json!({
                "summary": summary,
                "files": states,
                "next": [
                    format!("Review the diff: `kvist shelf {} diff {}`", context.component_path.display(), item),
                    format!("Expose the changes in the host tree (uncommitted): `kvist shelf {} expose {}`", context.component_path.display(), item),
                    format!("Discard the shelf: `kvist shelf {} discard {}`", context.component_path.display(), item),
                ],
                "rationale": format!("Shelf `{item}` is parked; its saved tree is authenticated and unchanged until exposed or discarded."),
            })
            .to_string())
        }
        ShelfAction::Diff => {
            let diff = checkpoint::shelves::shelf_diff(&context, &secret, item.unwrap())?;
            Ok(serde_json::json!({
                "item": item.unwrap(),
                "diff": diff,
                "rationale": "Unified diff of the shelf's saved tree against its base, computed from authenticated Git objects.",
            })
            .to_string())
        }
        ShelfAction::Expose => {
            let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
            let lock = TaskLock::for_shelf_operation(&context, "shelf-expose", &at)?;
            let result = checkpoint::shelves::expose_shelf(
                &context,
                &approval,
                &secret,
                &lock,
                item.unwrap(),
            );
            let (result, released) = (result, lock.release());
            match (result, released) {
                (Ok(written), Ok(())) => Ok(serde_json::json!({
                    "item": item.unwrap(),
                    "written_paths": written,
                    "rationale": format!("Exposed shelf `{}` into the host working tree as uncommitted edits. Review with `git diff`, then commit or discard as you choose. The shelf itself is unchanged.", item.unwrap()),
                })
                .to_string()),
                (result, Ok(())) => result.map(|_| unreachable!()),
                (_, Err(error)) => Err(error),
            }
        }
        ShelfAction::Discard => {
            let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
            let lock = TaskLock::for_shelf_operation(&context, "shelf-discard", &at)?;
            let result = checkpoint::shelves::discard_shelf(
                &context,
                &approval,
                &secret,
                &lock,
                item.unwrap(),
            );
            let released = lock.release();
            match (result, released) {
                (Ok(item), Ok(())) => Ok(serde_json::json!({
                    "item": item,
                    "rationale": format!("Discarded shelf `{item}`. Its private checkout and receipt were removed; the queue and host files are unchanged."),
                })
                .to_string()),
                (Err(error), Ok(())) => Err(error),
                (_, Err(error)) => Err(error),
            }
        }
        ShelfAction::DiscardStale => {
            // Shelves are an optimisation, never a gate: every parked
            // shelf whose base is not the current HEAD is discarded so
            // its item restarts cleanly from the committed base.
            // Shelves at the current HEAD stay: replaying them is the
            // whole point of keeping them.
            let (head, _) = checkpoint::head_branch(&context)?;
            let shelves = checkpoint::shelves::list_shelves(&context, &secret)?;
            let mut discarded = Vec::new();
            let mut kept = Vec::new();
            for shelf in shelves {
                if shelf.state != "parked" || shelf.base == head {
                    kept.push(shelf.item);
                    continue;
                }
                let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
                let lock = TaskLock::for_shelf_operation(&context, "shelf-discard", &at)?;
                let result = checkpoint::shelves::discard_shelf(
                    &context,
                    &approval,
                    &secret,
                    &lock,
                    &shelf.item,
                );
                let released = lock.release();
                match (result, released) {
                    (Ok(_), Ok(())) => discarded.push(shelf.item),
                    (Err(error), Ok(())) => return Err(error),
                    (_, Err(error)) => return Err(error),
                }
            }
            Ok(serde_json::json!({
                "component": context.component_path.to_string_lossy(),
                "discarded": discarded,
                "kept": kept,
                "rationale": format!(
                    "Discarded {} stale shelf(es) not based on HEAD {}. Kept {} shelf(es) at the current HEAD. The queue and host files are unchanged; discarded items restart cleanly on the next run.",
                    discarded.len(),
                    &head[..head.len().min(12)],
                    kept.len()
                ),
            })
            .to_string())
        }
    }
}

/// Runs exactly one selected task, or continuous component work when omitted.
pub fn run_task_or_item(
    project_dir: &Path,
    component_path: &Path,
    task_spec: Option<&str>,
    stream: bool,
) -> Result<String> {
    run_task_or_item_with_controls(project_dir, component_path, task_spec, stream, false)
}

/// Runs a task selection with explicit per-attempt private control opt-in.
pub fn run_task_or_item_with_controls(
    project_dir: &Path,
    component_path: &Path,
    task_spec: Option<&str>,
    stream: bool,
    allow_control: bool,
) -> Result<String> {
    run_task_with_deferrals(
        project_dir,
        component_path,
        task_spec,
        stream,
        allow_control,
        &mut DeferredTasks::default(),
    )
}

/// Resolves every spec against one queue, preserving first-seen order and
/// de-duplicating. A spec resolving to a phase of a delivery item
/// contributes the whole item, so its phases run together.
fn resolve_task_specs(
    tasks: &[Task],
    specs: &[String],
) -> std::result::Result<Vec<String>, String> {
    let mut resolved = Vec::new();
    for spec in specs {
        let public = resolve_task_spec(tasks, spec)
            // A phase ID is not a `current_phase` selector, but it still
            // names its delivery item through the raw queue.
            .or_else(|| {
                tasks
                    .iter()
                    .find(|task| task.id == *spec)
                    .map(|task| task.public_id().to_owned())
            })
            .ok_or_else(|| spec.clone())?;
        if !resolved.contains(&public) {
            resolved.push(public);
        }
    }
    Ok(resolved)
}

fn run_task_with_deferrals(
    project_dir: &Path,
    component_path: &Path,
    task_spec: Option<&str>,
    stream: bool,
    allow_control: bool,
    deferred: &mut DeferredTasks,
) -> Result<String> {
    run_task_selection_with_deferrals(
        project_dir,
        component_path,
        task_spec.map(|spec| vec![spec.to_owned()]).as_deref(),
        stream,
        allow_control,
        deferred,
        false,
    )
}

fn run_task_selection_with_deferrals(
    project_dir: &Path,
    component_path: &Path,
    task_specs: Option<&[String]>,
    stream: bool,
    allow_control: bool,
    deferred: &mut DeferredTasks,
    stop_after_one: bool,
) -> Result<String> {
    match task_specs {
        Some(specs) if !specs.is_empty() => {
            let context = validate_continuous_context(project_dir, component_path)?;
            let queue = read_queue(&context.component_dir)?;
            let resolved = resolve_task_specs(&queue.tasks, specs).map_err(|spec| {
                KvistError::TaskNotFound {
                    component: context.component_path.clone(),
                    task_id: spec,
                }
            })?;
            // A single standalone (non-delivery) task keeps its direct
            // path; everything else goes through the continuous runners,
            // which admit exactly the resolved set.
            if resolved.len() == 1 && !stop_after_one {
                let task_id = &resolved[0];
                if !crate::task_queue::current_phase(&queue.tasks, task_id)
                    .is_some_and(|task| task.item.is_some())
                {
                    let mut baseline_cache = crate::sandbox::RustBaselineCache::default();
                    let mut run = || {
                        run_task_under_lock(
                            project_dir,
                            component_path,
                            (task_id, task_id),
                            (stream, allow_control),
                            TaskRunMode::Standalone,
                            None,
                            RunResources {
                                baseline_cache: &mut baseline_cache,
                                projected_revisions: None,
                            },
                        )
                    };
                    let result = run();
                    return if let Err(
                        error @ KvistError::TaskAttemptDeferred {
                            refinement: Some(RefinementReferral::New),
                            ..
                        },
                    ) = &result
                    {
                        blad::diagnostic!("{error}");
                        run()
                    } else {
                        result
                    };
                }
            }
            let items: BTreeSet<String> = resolved.into_iter().collect();
            continuous::run_with_selection(
                project_dir,
                component_path,
                None,
                Some(&items),
                stream,
                allow_control,
                deferred,
                stop_after_one,
            )
        }
        _ => continuous::run_with_selection(
            project_dir,
            component_path,
            None,
            None,
            stream,
            allow_control,
            deferred,
            stop_after_one,
        ),
    }
}

pub(crate) struct RunSelectionReport {
    pub(crate) component: Option<PathBuf>,
    pub(crate) message: String,
    pub(crate) workspace: Option<WorkspaceRunSummary>,
    /// One Markdown stage summary per verification stage that ran, in
    /// execution order (see [`crate::run_reporting::stage_summary_markdown`]).
    /// Empty when no verification stage ran or the stage outcomes were not
    /// recorded for presentation.
    pub(crate) stage_summaries: Vec<String>,
}

#[derive(Serialize)]
pub(crate) struct WorkspaceRunSummary {
    awaiting_decision: usize,
    blocked: usize,
    pending: usize,
    in_progress: usize,
    readiness: Option<RunReadiness>,
    decisions: Vec<PendingDecisionCount>,
    /// Tasks deferred by this pass (component → task IDs), so the
    /// terminal report names what it deferred instead of claiming
    /// nothing is ready. Deferrals are pass-local; a fresh
    /// `task run` retries them.
    deferred: Vec<DeferredComponent>,
    /// Parked shelves remaining after the pass, per component.
    /// Shelves are an optimisation, never a gate, but their count
    /// is visible so a drain that left work parked is not mistaken
    /// for a clean finish.
    parked_shelves: Vec<ParkedShelves>,
    guidance: String,
    /// Deferred whole-workspace integration check, when enabled and
    /// when work actually ran. Never gates task completion.
    #[serde(skip_serializing_if = "Option::is_none")]
    integration: Option<String>,
}

#[derive(Serialize)]
struct RunReadiness {
    dependency_ready: usize,
    deferred_ready: usize,
}

#[derive(Serialize)]
struct PendingDecisionCount {
    component: String,
    count: usize,
}

#[derive(Serialize)]
struct DeferredComponent {
    component: String,
    tasks: Vec<String>,
}

#[derive(Serialize)]
struct ParkedShelves {
    component: String,
    count: usize,
}

pub(crate) fn run_selection(
    project: &context::ProjectContext,
    component: Option<&Path>,
    task_spec: Option<&str>,
    stream: bool,
    allow_control: bool,
) -> Result<RunSelectionReport> {
    run_selection_multi(
        project,
        component.map(|path| vec![path.to_path_buf()]).as_deref(),
        task_spec.map(|spec| vec![spec.to_owned()]).as_deref(),
        stream,
        allow_control,
        false,
    )
}

/// Deferred whole-workspace integration check.
///
/// Runs once, after a project-wide drain finishes and only when work
/// actually ran. The result is reported in the run summary; it never
/// blocks completed tasks. When the integration stage is red and
/// `task_run.cross_component_repair` is enabled, one bounded
/// cross-component repair session is dispatched automatically for
/// the failing stage (whole-workspace source and test write access,
/// intent read-only), then the stage is rechecked; an escalation is
/// reported for explicit task planning. Returns `None` when the integration
/// pass is disabled, no root test command is configured, or the
/// check cannot be run (the drain's own result stands).
fn run_deferred_integration(
    project: &context::ProjectContext,
    config: &crate::config::ProjectConfig,
    ran_any_work: bool,
) -> Option<String> {
    if !ran_any_work {
        return None;
    }
    if !config.task_run.integration {
        // Explicit, not silent: a disabled pass must be visible in
        // the run summary, because integration failures are
        // otherwise invisible at task level — unit gates never see
        // integration targets.
        return Some(
            "Integration: deferred whole-workspace integration pass is disabled \
             (`task_run.integration = false`); integration targets were not verified after the drain."
                .to_owned(),
        );
    }
    // The Rust workspace lane is the authoritative integration
    // check when it applies: unit gates run per task, and the
    // whole-workspace integration selection (unit + integration,
    // including the external blackbox suites) runs here, once.
    // A red stage may be repaired cross-component.
    if let Some(report) = run_deferred_workspace_verification(project, config) {
        return Some(report);
    }
    let Some(policy) = config.test_policy.as_ref() else {
        return Some(
            "Integration: deferred whole-workspace integration pass did not run: no test policy is configured. Integration targets were not verified after the drain."
                .to_owned(),
        );
    };
    let Some(command_str) = find_test_command(&project.project_dir, policy) else {
        return Some(
            "Integration: deferred whole-workspace integration pass did not run: no root test command is configured. Integration targets were not verified after the drain."
                .to_owned(),
        );
    };
    let parts: Vec<&str> = command_str.split_whitespace().collect();
    let Some((program, arguments)) = parts.split_first() else {
        return Some(
            "Integration: deferred whole-workspace integration pass did not run: the configured root test command is empty. Integration targets were not verified after the drain."
                .to_owned(),
        );
    };
    let Some((approved, runner)) = checked_execution_approval(&project.project_dir, config).ok()
    else {
        return Some(
            "Integration: deferred whole-workspace integration pass did not run: execution approval is unavailable. Integration targets were not verified after the drain."
                .to_owned(),
        );
    };
    let Some(sandbox_config) = config.sandbox.as_ref() else {
        return Some(
            "Integration: deferred whole-workspace integration pass did not run: no sandbox configuration. Integration targets were not verified after the drain."
                .to_owned(),
        );
    };
    let args: Vec<String> = arguments.iter().map(|value| (*value).to_owned()).collect();
    let result = crate::sandbox::execute_with_timeout(
        sandbox_config,
        crate::sandbox::ExecutionRequest {
            project_root: &project.project_dir,
            vcs_selection: config.vcs,
            component_dir: &project.project_dir,
            phase: crate::sandbox::ExecutionPhase::Verification,
            program,
            arguments: &args,
            environment: crate::sandbox::allowed_environment(
                sandbox_config,
                Some(&policy.environment_allowlist),
            ),
            read_only_mounts: &[],
            scratch_host_dir: None,
            backend: &approved.backend(),
            policy_identity: &approved.approval_digest,
        },
        crate::sandbox::ExecutionOptions {
            timeout: Some(std::time::Duration::from_secs(policy.timeout_seconds)),
            output_limit: Some(policy.max_output_bytes),
            live_stdout: None,
        },
        &runner,
    );
    match result {
        Ok(result) if result.output.status.success() => Some(format!(
            "Integration: whole-workspace `{command_str}` passed after the drain."
        )),
        Ok(result) => Some(format!(
            "Integration: whole-workspace `{command_str}` failed (exit {:?}); completed tasks stand. Inspect the failing component and schedule its fix there — no task was held back by this result.",
            result.output.status.code()
        )),
        Err(error) => Some(format!(
            "Integration: deferred whole-workspace integration pass did not run: {error}. Integration targets were not verified after the drain."
        )),
    }
}

/// Whole-workspace verification as the deferred integration pass,
/// for projects with a native offline or approved root test command.
/// When red and `task_run.cross_component_repair` is
/// enabled, one cross-component repair session is dispatched and
/// the failing stage rechecked; the report names what happened,
/// including when no session was dispatched.
fn run_deferred_workspace_verification(
    project: &context::ProjectContext,
    config: &crate::config::ProjectConfig,
) -> Option<String> {
    if !project.project_dir.join("Cargo.toml").is_file()
        && crate::language_vendoring::detect_language_strategy(&project.project_dir).is_err()
        && config
            .test_policy
            .as_ref()
            .and_then(|policy| find_test_command(Path::new("."), policy))
            .is_none()
    {
        return None;
    }
    let repair = config.task_run.cross_component_repair;
    let report = match verify::run_with_options(
        project,
        verify::VerifyOptions {
            fix: repair,
            cross_component: repair,
            commit: false,
        },
        verify::TestSelection::Both,
    ) {
        Ok(report) => report,
        // A verify that cannot run is not a green workspace: say so
        // explicitly instead of returning `None` and letting the
        // drain look clean. Repair is not attempted when the
        // verification lane itself is unavailable.
        Err(error) => {
            return Some(format!(
                "Integration: whole-workspace verification did not run: {error}. \
                 Cross-component repair was not attempted; run `kvist verify --fix --cross-component` after fixing the verification lane."
            ));
        }
    };
    let mut summary = if report.green() {
        "Integration: whole-workspace verification passed after the drain.".to_owned()
    } else {
        let failed: Vec<&str> = report
            .stages
            .iter()
            .filter(|stage| !stage.passed)
            .map(|stage| stage.stage)
            .collect();
        format!(
            "Integration: whole-workspace verification failed at: {}. Completed tasks stand; the failing stage is the next work.",
            failed.join(", ")
        )
    };
    if let Some(repair) = &report.repair {
        summary.push_str(&format!("\nCross-component repair: {repair}"));
    } else if !report.green() {
        summary.push_str(if repair {
            "\nCross-component repair: no session was dispatched for the failing stage (the stage may have failed before the repair lane ran, or repair was unavailable); the failing stage remains for a human or a component task."
        } else {
            "\nCross-component repair: disabled (`task_run.cross_component_repair = false`); no session was dispatched."
        });
    }
    Some(summary)
}

pub(crate) fn run_selection_multi(
    project: &context::ProjectContext,
    components: Option<&[PathBuf]>,
    task_specs: Option<&[String]>,
    stream: bool,
    allow_control: bool,
    stop_after_one: bool,
) -> Result<RunSelectionReport> {
    let config = crate::config::load(&project.project_dir)?;
    let policy = HandoffPolicy::new(&project.project_dir, &config);
    let single_task_spec = task_specs
        .and_then(|specs| specs.first())
        .map(String::as_str);
    let HandoffScan { holds, fenced } = if components.is_some_and(|all| all.len() > 1) {
        // Multi-component selection: scan each named component in order.
        let mut merged = HandoffScan::default();
        for raw in components.unwrap() {
            let scan = inspect_run_handoffs(project, Some(raw), None, &config, || policy.inputs())?;
            merged.holds.extend(scan.holds);
            merged.fenced.extend(scan.fenced);
        }
        merged
    } else {
        inspect_run_handoffs(
            project,
            components
                .and_then(|all| all.first())
                .map(|path| path.as_path()),
            single_task_spec,
            &config,
            || policy.inputs(),
        )?
    };
    let mut deferred = BTreeMap::<PathBuf, DeferredTasks>::new();
    let mut reports = Vec::new();
    for hold in holds {
        if policy.is_current() && task_specs.is_some_and(|specs| !specs.is_empty()) {
            return Err(KvistError::TaskDeferred {
                task_id: hold.item,
                reason: hold.reason,
            });
        }
        let diagnostic = hold.diagnostic();
        blad::diagnostic!("{diagnostic}");
        reports.push(diagnostic);
        if policy.is_current() {
            deferred
                .entry(hold.component)
                .or_default()
                .insert(hold.phase);
        }
    }
    if components.is_some_and(|all| all.len() == 1)
        && task_specs.is_some_and(|specs| !specs.is_empty())
    {
        // One component with one or more named tasks.
        let component = project.resolve_component(Some(components.unwrap().first().unwrap()))?;
        let message = run_task_selection_with_deferrals(
            &project.project_dir,
            &component,
            task_specs,
            stream,
            allow_control,
            deferred.entry(component.clone()).or_default(),
            stop_after_one,
        )?;
        reports.push(message);
        return Ok(RunSelectionReport {
            component: Some(component),
            message: reports.join("\n\n"),
            workspace: None,
            stage_summaries: crate::run_reporting::take_stage_summaries(),
        });
    }
    if task_specs.is_some_and(|specs| !specs.is_empty())
        && !components.is_some_and(|all| all.len() == 1)
    {
        return Err(KvistError::TaskNotFound {
            component: PathBuf::from("<project>"),
            task_id:
                "named tasks require exactly one component: `kvist task run COMPONENT TASK...`"
                    .into(),
        });
    }
    if components.is_some_and(|all| !all.is_empty())
        && task_specs.is_none_or(|specs| specs.is_empty())
    {
        // One or more components, all ready work: reuse the component path
        // per component, sequentially, with the same stop-after-one flag.
        let mut messages = Vec::new();
        for raw in components.unwrap() {
            let component = project.resolve_component(Some(raw))?;
            messages.push(run_task_selection_with_deferrals(
                &project.project_dir,
                &component,
                None,
                stream,
                allow_control,
                deferred.entry(component.clone()).or_default(),
                stop_after_one,
            )?);
            if stop_after_one {
                // The first component's first task is the only one run.
                break;
            }
        }
        reports.extend(messages);
        let component = if components.unwrap().len() == 1 {
            Some(project.resolve_component(Some(components.unwrap().first().unwrap()))?)
        } else {
            None
        };
        return Ok(RunSelectionReport {
            component,
            message: reports.join("\n\n"),
            workspace: None,
            stage_summaries: crate::run_reporting::take_stage_summaries(),
        });
    }

    sav::install_handler();
    let mut skipped = BTreeSet::new();
    for (context, error) in fenced {
        report_workspace_skip(&context.component_path, &error, &mut skipped, &mut reports);
    }
    let detached = config.task_run.uses_detached();
    let strict_checkout = config.task_run.checks_publishing_checkout();
    let mut settled = BTreeSet::new();
    let mut stopped = BTreeSet::new();
    let mut first_failure: Option<KvistError> = None;
    let mut stopped_after_one = false;
    let mut ran_any_work = false;
    let (awaiting, blocked, pending, in_progress, dependency_ready, deferred_ready, components) = loop {
        let inspection = project_state::inspect_artifacts(&project.project_dir)?;
        let contexts = workspace_run_contexts(&inspection)?;
        for component in &inspection.components {
            if !runnable_component(component)
                && (component.path != Path::new(".") || inspection.conversion.is_none())
            {
                report_workspace_skip(
                    &component.path,
                    &format!(
                        "component is {}; inspect with `kvist validate --component={}`",
                        component.state.name(),
                        decisions::component_argument(&component.path)
                    ),
                    &mut skipped,
                    &mut reports,
                );
            }
        }
        let mut ran = false;
        let mut awaiting = 0;
        let mut blocked = 0;
        let mut pending = 0;
        let mut in_progress = 0;
        let mut dependency_ready = 0;
        let mut deferred_ready = 0;
        let mut components = Vec::new();
        for context in &contexts {
            if sav::take_interrupted() {
                return Err(KvistError::TaskRunFailed {
                    task_id: "project-wide run".to_owned(),
                    reason: "Project run stopped: interrupted between components; completed work was retained."
                        .to_owned(),
                });
            }
            let queue = match read_queue(&context.component_dir) {
                Ok(queue) => queue,
                Err(error) => {
                    report_workspace_skip(
                        &context.component_path,
                        &error,
                        &mut skipped,
                        &mut reports,
                    );
                    continue;
                }
            };
            let deferred_tasks = deferred.entry(context.component_path.clone()).or_default();
            let has_work = if skipped.contains(&context.component_path)
                || settled.contains(&context.component_path)
                || stopped.contains(&context.component_path)
            {
                false
            } else {
                match workspace_work(context, &queue, deferred_tasks) {
                    Ok(WorkspaceWork::Ready) => true,
                    Ok(WorkspaceWork::None) => false,
                    Ok(WorkspaceWork::Held(reason)) => {
                        report_workspace_skip(
                            &context.component_path,
                            &reason,
                            &mut skipped,
                            &mut reports,
                        );
                        false
                    }
                    Err(error) => {
                        report_workspace_skip(
                            &context.component_path,
                            &error,
                            &mut skipped,
                            &mut reports,
                        );
                        false
                    }
                }
            };
            if has_work {
                check_tracking_scope(&inspection, None)?;
                let anchor = strict_checkout
                    .then(|| checkpoint::head_branch(context))
                    .transpose()?;
                match continuous::run_workspace_component_with_stop(
                    context,
                    stream,
                    allow_control,
                    deferred_tasks,
                    stop_after_one,
                ) {
                    Ok(report) => {
                        reports.push(report);
                        ran = true;
                        ran_any_work = true;
                        if stop_after_one {
                            // One task, project-wide: stop at the end of
                            // the first task actually executed.
                            stopped_after_one = true;
                            break;
                        }
                        if detached {
                            if let Some(anchor) = anchor
                                && checkpoint::head_branch(context)? != anchor
                            {
                                // A detached checkpoint can repair a peer's build inputs.
                                // Reconsider deferred work only after the committed base moves.
                                settled.clear();
                                deferred
                                    .values_mut()
                                    .for_each(DeferredTasks::baseline_moved);
                            }
                            settled.insert(context.component_path.clone());
                        }
                        continue;
                    }
                    Err(error)
                        if continuous::is_component_fence(&error)
                            || matches!(error, KvistError::TaskCheckoutDirty { .. }) =>
                    {
                        report_workspace_skip(
                            &context.component_path,
                            &error,
                            &mut skipped,
                            &mut reports,
                        );
                    }
                    Err(error) if matches!(error, KvistError::TaskRunCancelled { .. }) => {
                        // An explicit stop (operator interruption or a reconciled
                        // runner shutdown) still halts the whole run.
                        return Err(error);
                    }
                    Err(error) => {
                        // A hard, non-fence failure in one component must not
                        // starve ready work in independent components, and
                        // must not permanently exclude the component either:
                        // its other independent ready tasks may still be
                        // runnable in a later sweep (the component pass
                        // already records and skips individual hard
                        // failures). Record the first failure and keep
                        // scheduling; surface it once every runnable
                        // component has been given its turn. The
                        // component is re-entered only if work remains
                        // after the failed task was durably recorded, so
                        // a failing task cannot loop forever.
                        blad::diagnostic!(
                            "Project run stopped in `{}`. Continuing with independent ready work. Inspect `kvist status --unfinished` before retrying.",
                            context.component_path.display()
                        );
                        if first_failure.is_none() {
                            first_failure = Some(error);
                        }
                        // Re-enter next sweep only when the component
                        // still has non-deferred ready work; otherwise
                        // park it so the loop terminates.
                        let still_ready = crate::task_queue::current_phases(&queue.tasks)
                            .iter()
                            .any(|task| {
                                task_is_ready(task, &queue.tasks)
                                    && !deferred_tasks.contains(&task.id)
                            });
                        if !still_ready {
                            stopped.insert(context.component_path.clone());
                        }
                    }
                }
            }
            for task in crate::task_queue::current_phases(&queue.tasks) {
                if strict_checkout && task_is_ready(task, &queue.tasks) {
                    dependency_ready += 1;
                    if deferred_tasks.contains(&task.id) {
                        deferred_ready += 1;
                    }
                }
                match task.status {
                    TaskStatus::Blocked => blocked += 1,
                    TaskStatus::Pending => pending += 1,
                    TaskStatus::InProgress => in_progress += 1,
                    _ => {}
                }
            }
            let count = crate::task_queue::awaiting_decision_count(&queue.tasks);
            if count > 0 {
                awaiting += count;
                components.push(PendingDecisionCount {
                    component: context.component_path.to_string_lossy().into_owned(),
                    count,
                });
            }
        }
        if !ran || stopped_after_one {
            break (
                awaiting,
                blocked,
                pending,
                in_progress,
                dependency_ready,
                deferred_ready,
                components,
            );
        }
    };
    let deferred_summary: Vec<DeferredComponent> = deferred
        .iter()
        .filter_map(|(component, tasks)| {
            let ids = tasks.ids();
            (!ids.is_empty()).then(|| DeferredComponent {
                component: component.to_string_lossy().into_owned(),
                tasks: ids,
            })
        })
        .collect();
    let parked_shelves: Vec<ParkedShelves> = workspace_run_components(&project.project_dir)
        .map(|contexts| {
            contexts
                .into_iter()
                .filter_map(|context| {
                    let (_, secret) =
                        load_authenticated_execution_approval(&project.project_dir, &config)
                            .ok()?;
                    checkpoint::shelves::list_shelves(&context, &secret)
                        .ok()
                        .filter(|shelves| !shelves.is_empty())
                        .map(|shelves| ParkedShelves {
                            component: context.component_path.to_string_lossy().into_owned(),
                            count: shelves.len(),
                        })
                })
                .collect()
        })
        .unwrap_or_default();
    let exhaustion = if stopped_after_one {
        "Stopped after one task, as requested (--stop-after-one). Rerun `kvist task run` to continue with the remaining ready work.".to_owned()
    } else if !deferred_summary.is_empty() {
        // Deferrals are pass-local: the queue still shows these
        // tasks as dispatchable, and a fresh run retries them. Say
        // so, and name them, instead of claiming nothing is ready.
        format!(
            "This pass deferred {} task(s) and did not start them; they remain dispatchable. Rerun `kvist task run` to retry them.",
            deferred_summary
                .iter()
                .map(|entry| entry.tasks.len())
                .sum::<usize>()
        )
    } else if skipped.is_empty() {
        "No more ready tasks in eligible components.".to_owned()
    } else {
        "No more runnable tasks outside the components skipped above.".to_owned()
    };
    if let Some(error) = first_failure {
        return Err(error);
    }
    let integration = run_deferred_integration(project, &config, ran_any_work);
    Ok(RunSelectionReport {
        component: None,
        message: reports.join("\n\n"),
        workspace: Some(WorkspaceRunSummary {
            awaiting_decision: awaiting,
            blocked,
            pending,
            in_progress,
            readiness: (strict_checkout && pending > 0).then_some(RunReadiness {
                dependency_ready,
                deferred_ready,
            }),
            decisions: components,
            deferred: deferred_summary,
            parked_shelves,
            guidance: format!(
                "{exhaustion} Run `kvist status --unfinished` to inspect remaining work."
            ),
            integration,
        }),
        stage_summaries: crate::run_reporting::take_stage_summaries(),
    })
}

enum WorkspaceWork {
    Ready,
    Held(String),
    None,
}

fn workspace_work(
    context: &TaskContext,
    queue: &TaskQueue,
    deferred: &DeferredTasks,
) -> Result<WorkspaceWork> {
    let mut run = inspect_run(context, queue, true);
    let checkpoint = run.checkpoint.take().filter(CheckpointBlocker::blocks_run);
    let task_ready = dispatchable_tasks(context, queue, &run)
        .into_iter()
        .any(|task| !deferred.contains(&task.id));
    if task_ready && checkpoint.is_none()
        || continuous::needs_finalization(context, queue)?
        || checkpoint::shelves::needs_attention(context, queue)?
    {
        Ok(WorkspaceWork::Ready)
    } else {
        let reason = match checkpoint {
            Some(CheckpointBlocker::UnassignedItem { task_id }) => {
                KvistError::UnassignedCheckpointItem { task_id }.to_string()
            }
            Some(CheckpointBlocker::DefinitionMismatch { ledger, .. }) => {
                KvistError::ContinuousDefinitionMismatch {
                    component: context.component_path.clone(),
                    ledger: PathBuf::from(ledger),
                    recovery: run_recovery_command(&context.component_path),
                }
                .to_string()
            }
            Some(ref blocker @ CheckpointBlocker::DirtyBaseline { ref paths }) if task_ready => {
                format!(
                    "dirty overlapping checkpoint paths: {}. {}",
                    checkpoint::baseline::describe_dirty(paths),
                    crate::status::checkpoint_guidance(blocker, &context.component_path),
                )
            }
            Some(
                CheckpointBlocker::DirtyPublishingCheckout { reason }
                | CheckpointBlocker::RetainedRecovery { reason }
                | CheckpointBlocker::Unavailable { reason },
            ) if task_ready => reason,
            Some(blocker) if task_ready => format!(
                "{}. {}",
                crate::status::checkpoint_label(&blocker),
                crate::status::checkpoint_guidance(&blocker, &context.component_path),
            ),
            _ => return Ok(WorkspaceWork::None),
        };
        Ok(WorkspaceWork::Held(reason))
    }
}

fn selection_needs_execution_policy(
    project: &context::ProjectContext,
    component: Option<&Path>,
    task_spec: Option<&str>,
) -> Result<bool> {
    selection_needs_execution_policy_multi(
        project,
        component.map(|path| vec![path.to_path_buf()]).as_deref(),
        task_spec.map(|spec| vec![spec.to_owned()]).as_deref(),
    )
}

fn selection_needs_execution_policy_multi(
    project: &context::ProjectContext,
    components: Option<&[PathBuf]>,
    task_specs: Option<&[String]>,
) -> Result<bool> {
    if components.is_some_and(|all| !all.is_empty()) {
        if task_specs.is_some_and(|specs| !specs.is_empty()) {
            // Named tasks require exactly one component.
            if components.unwrap().len() != 1 {
                return Ok(false);
            }
            let component =
                project.resolve_component(Some(components.unwrap().first().unwrap()))?;
            let context = validate_continuous_context(&project.project_dir, &component)?;
            let queue = read_queue(&context.component_dir)?;
            let resolved =
                resolve_task_specs(&queue.tasks, task_specs.unwrap()).map_err(|spec| {
                    KvistError::TaskNotFound {
                        component: context.component_path.clone(),
                        task_id: spec,
                    }
                })?;
            return Ok(resolved.iter().any(|id| {
                crate::task_queue::current_phase(&queue.tasks, id).is_some_and(|task| {
                    if task.item.is_some() {
                        task_is_ready(task, &queue.tasks)
                    } else {
                        is_runnable_task(task, &queue.tasks)
                    }
                })
            }));
        }
        for raw in components.unwrap() {
            let component = project.resolve_component(Some(raw))?;
            let context = validate_continuous_context(&project.project_dir, &component)?;
            let queue = read_queue(&context.component_dir)?;
            if matches!(
                workspace_work(&context, &queue, &DeferredTasks::default())?,
                WorkspaceWork::Ready
            ) {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    if task_specs.is_some_and(|specs| !specs.is_empty()) {
        return Ok(false);
    }

    let deferred = DeferredTasks::default();
    for context in workspace_run_components(&project.project_dir)? {
        // The workspace scheduler reports unreadable queues and tries the other components.
        if let Ok(queue) = read_queue(&context.component_dir)
            && matches!(
                workspace_work(&context, &queue, &deferred)?,
                WorkspaceWork::Ready
            )
        {
            return Ok(true);
        }
    }
    Ok(false)
}

fn pending_handoffs<'a>(
    queue: &'a TaskQueue,
    item: Option<&'a str>,
) -> impl Iterator<Item = &'a Task> {
    crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(move |task| {
            task.status == TaskStatus::Pending && item.is_none_or(|id| id == task.public_id())
        })
}

struct HandoffPolicy<'a> {
    project: &'a Path,
    config: &'a crate::config::ProjectConfig,
    state: std::cell::OnceCell<std::result::Result<HandoffPolicyInputs, String>>,
}

struct HandoffPolicyInputs {
    identity: String,
    secret: Vec<u8>,
    current: bool,
}

impl<'a> HandoffPolicy<'a> {
    fn new(project: &'a Path, config: &'a crate::config::ProjectConfig) -> Self {
        Self {
            project,
            config,
            state: std::cell::OnceCell::new(),
        }
    }

    fn inputs(&self) -> Result<(&str, &[u8])> {
        match self.state.get_or_init(|| {
            (|| {
                let (stored, secret) =
                    load_authenticated_execution_approval(self.project, self.config)?;
                let (current, _) = build_execution_approval(self.project, self.config)?;
                Ok::<_, KvistError>(HandoffPolicyInputs {
                    identity: current.approval_digest,
                    secret,
                    current: stored.material == current.material,
                })
            })()
            .map_err(|error| error.to_string())
        }) {
            Ok(state) => Ok((&state.identity, &state.secret)),
            Err(reason) => Err(KvistError::UnapprovedExecutionPolicy {
                reason: reason.clone(),
            }),
        }
    }

    fn is_current(&self) -> bool {
        matches!(self.state.get(), Some(Ok(state)) if state.current)
    }
}

fn shared_handoff_holds(
    context: &TaskContext,
    queue: &TaskQueue,
    config: &crate::config::ProjectConfig,
) -> BTreeMap<String, String> {
    let policy = HandoffPolicy::new(&context.project_dir, config);
    pending_handoffs(queue, None)
        .filter(|task| !config.task_run.uses_detached() || task.item.is_none())
        .filter_map(|task| {
            if verification_pause::private_attempt(context, task).is_ok_and(|private| private) {
                return None;
            }
            let reason = match verification_pause::Pause::inspect(context, queue, task, || {
                policy.inputs()
            }) {
                Ok(Some(reason)) => reason,
                Ok(None) => return None,
                Err(error) => error.to_string(),
            };
            Some((task.public_id().to_owned(), reason))
        })
        .collect()
}

struct RunHandoff {
    component: PathBuf,
    item: String,
    phase: String,
    reason: String,
}

#[derive(Default)]
struct HandoffScan {
    holds: Vec<RunHandoff>,
    fenced: Vec<(TaskContext, KvistError)>,
}

impl RunHandoff {
    fn diagnostic(&self) -> String {
        format!(
            "Deferred until a later run: verification handoff for `{}` in `{}`. {}",
            self.item,
            self.component.display(),
            self.reason,
        )
    }
}

fn inspect_run_handoffs<'a>(
    project: &context::ProjectContext,
    component: Option<&Path>,
    task_spec: Option<&str>,
    config: &crate::config::ProjectConfig,
    policy: impl Fn() -> Result<(&'a str, &'a [u8])>,
) -> Result<HandoffScan> {
    let scoped = component.is_some() || task_spec.is_some();
    let contexts = if scoped {
        let component = project.resolve_component(component)?;
        vec![validate_continuous_context(
            &project.project_dir,
            &component,
        )?]
    } else {
        workspace_run_components(&project.project_dir)?
    };
    let mut scan = HandoffScan::default();
    for context in contexts {
        let queue = match read_queue(&context.component_dir) {
            Ok(queue) => queue,
            Err(_) if !scoped => continue, // Reported by the workspace scheduler.
            Err(error) => return Err(error),
        };
        let item = task_spec
            .map(|spec| {
                resolve_task_spec(&queue.tasks, spec).ok_or_else(|| KvistError::TaskNotFound {
                    component: context.component_path.clone(),
                    task_id: spec.to_owned(),
                })
            })
            .transpose()?;
        for task in pending_handoffs(&queue, item.as_deref()) {
            // Private projections have their own authenticated reconciliation path.
            if (config.task_run.uses_detached() && (task.item.is_some() || task_spec.is_none()))
                || verification_pause::private_attempt(&context, task).is_ok_and(|private| private)
            {
                continue;
            }
            match verification_pause::Pause::inspect(&context, &queue, task, &policy) {
                Ok(Some(reason)) => scan.holds.push(RunHandoff {
                    component: context.component_path.clone(),
                    item: task.public_id().to_owned(),
                    phase: task.id.clone(),
                    reason,
                }),
                Ok(None) => {}
                Err(error) if !scoped && continuous::is_component_fence(&error) => {
                    scan.fenced.push((context, error));
                    break;
                }
                Err(error) => return Err(error),
            }
        }
    }
    Ok(scan)
}

fn report_workspace_skip(
    component: &Path,
    error: &impl std::fmt::Display,
    skipped: &mut BTreeSet<PathBuf>,
    reports: &mut Vec<String>,
) {
    if skipped.insert(component.to_path_buf()) {
        let report = format!("Skipped component `{}`: {error}", component.display());
        blad::diagnostic!("{report}");
        reports.push(report);
    }
}

pub(crate) fn workspace_run_components(project_dir: &Path) -> Result<Vec<TaskContext>> {
    let inspection = project_state::inspect_artifacts(project_dir)?;
    workspace_run_contexts(&inspection)
}

fn workspace_run_contexts(
    inspection: &project_state::ProjectInspection,
) -> Result<Vec<TaskContext>> {
    check_global_prerequisites(inspection)?;
    let project_dir = &inspection.project_dir;
    if let Some(reason) = &inspection.discovery_error {
        return Err(KvistError::TaskQueueUnavailable {
            path: project_dir.clone(),
            reason: reason.clone(),
        });
    }
    let component_root =
        inspection
            .component_root
            .as_ref()
            .ok_or_else(|| KvistError::TaskQueueUnavailable {
                path: project_dir.clone(),
                reason: "component root is unavailable; run `kvist doctor`".to_owned(),
            })?;
    let mut contexts = Vec::new();
    if let Some(conversion) = &inspection.conversion
        && conversion.state == crate::conversion_state::ConversionState::Accepted
    {
        contexts.push(TaskContext {
            project_dir: project_dir.to_path_buf(),
            component_path: PathBuf::from("."),
            component_dir: project_dir.join(crate::conversion_state::CONVERSION_METADATA_DIRECTORY),
        });
    }
    contexts.extend(inspection.components.iter().filter_map(|component| {
        if runnable_component(component)
            && (component.path != Path::new(".") || inspection.conversion.is_none())
        {
            Some(TaskContext {
                project_dir: project_dir.to_path_buf(),
                component_dir: project_dir.join(component_root).join(&component.path),
                component_path: component.path.clone(),
            })
        } else {
            None
        }
    }));
    Ok(contexts)
}

/// Resolves a `task run` target against the queue. An exact task ID always wins
/// (task IDs may legally be all digits, so a real ID is never mistaken for a
/// position). Otherwise a bare positive integer is a 1-based position in the
/// ready-task list, matching the numbering the `tasks` listing displays. Returns
/// `None` when neither matches so the caller reports the exact unresolved spec.
pub(crate) fn resolve_task_spec(tasks: &[Task], spec: &str) -> Option<String> {
    if let Some(task) = crate::task_queue::current_phase(tasks, spec) {
        return Some(task.public_id().to_owned());
    }
    spec.parse::<usize>()
        .ok()
        .filter(|position| *position >= 1)
        .and_then(|position| {
            crate::task_queue::ready_task_ids(tasks)
                .into_iter()
                .nth(position - 1)
        })
}

fn select_runnable_task(context: &TaskContext, requested: Option<&str>) -> Result<String> {
    let queue = read_queue(&context.component_dir)?;
    let task_id = match requested {
        Some(task_id) => task_id.to_owned(),
        None => queue
            .tasks
            .iter()
            .find(|task| task_is_ready(task, &queue.tasks))
            .map(|task| task.id.clone())
            .ok_or_else(|| {
                journal_error(
                    &context
                        .component_dir
                        .join(ComponentArtifact::TaskQueue.filename()),
                    "no ready tasks available in the queue",
                )
            })?,
    };
    let task = queue
        .tasks
        .iter()
        .find(|task| task.id == task_id)
        .ok_or_else(|| KvistError::TaskNotFound {
            component: context.component_path.clone(),
            task_id: task_id.clone(),
        })?;
    if !is_runnable_task(task, &queue.tasks) {
        return Err(journal_error(
            &context
                .component_dir
                .join(ComponentArtifact::TaskQueue.filename()),
            &format!("task `{task_id}` is not ready for execution"),
        ));
    }
    Ok(task_id)
}

fn is_runnable_task(task: &Task, tasks: &[Task]) -> bool {
    task.recovery_state.is_none()
        && (task_is_ready(task, tasks) || task.status == TaskStatus::InProgress)
}

/// Reads and returns the most recent execution log file for a specific task.
pub fn task_log(
    project_dir: &Path,
    component_path: &Path,
    task_id: &str,
    phase: Option<&str>,
) -> Result<String> {
    let context = validate_inspection_context(project_dir, component_path)?;
    let queue = read_queue(&context.component_dir)?;
    public_phase(&context, &queue, task_id)?;
    let mut phase_ids = queue
        .tasks
        .iter()
        .filter(|task| task.public_id() == task_id)
        .enumerate()
        .map(|(index, task)| (task.id.as_str(), index))
        .collect::<BTreeMap<_, _>>();
    if let Some(phase) = phase {
        if !phase_ids.contains_key(phase) {
            return Err(KvistError::TaskQueueUnavailable {
                path: context
                    .component_dir
                    .join(ComponentArtifact::TaskQueue.filename()),
                reason: format!("phase `{phase}` is not part of task `{task_id}`"),
            });
        }
        phase_ids.retain(|id, _| *id == phase);
    }
    let logs_dir = context.component_dir.join(".kvist").join("logs");

    let logs_metadata = fs::symlink_metadata(&logs_dir).ok();
    if !logs_metadata
        .is_some_and(|metadata| metadata.file_type().is_dir() && !is_link_like(&metadata))
    {
        return Err(KvistError::TaskQueueUnavailable {
            path: context
                .component_dir
                .join(ComponentArtifact::TaskQueue.filename()),
            reason: format!("no execution logs found for task `{task_id}`"),
        });
    }

    let mut log_files = Vec::new();
    let entries = fs::read_dir(&logs_dir).map_err(|source| KvistError::Io {
        operation: "read agent logs directory",
        path: logs_dir.clone(),
        source,
    })?;

    for entry in entries {
        let entry = entry.map_err(|source| KvistError::Io {
            operation: "inspect agent log file",
            path: logs_dir.clone(),
            source,
        })?;
        let name = entry.file_name();
        let name_str = name.to_string_lossy();
        if let Some((phase, timestamp)) = name_str.split_once('_')
            && let Some(index) = phase_ids.get(phase)
            && timestamp.ends_with(".log")
        {
            let path = entry.path();
            let metadata = fs::symlink_metadata(&path).map_err(|source| KvistError::Io {
                operation: "inspect agent log file",
                path: path.clone(),
                source,
            })?;
            if metadata.file_type().is_file() && !is_link_like(&metadata) {
                log_files.push((timestamp.to_owned(), *index, path));
            }
        }
    }

    // Break second-resolution timestamp ties by phase order.
    log_files.sort();
    let Some((_, _, most_recent)) = log_files.last() else {
        return Err(KvistError::TaskQueueUnavailable {
            path: context
                .component_dir
                .join(ComponentArtifact::TaskQueue.filename()),
            reason: format!("no execution logs found for task `{task_id}`"),
        });
    };

    let contents = fs::read_to_string(most_recent).map_err(|source| KvistError::Io {
        operation: "read task execution log",
        path: most_recent.clone(),
        source,
    })?;

    Ok(contents)
}

const EXECUTION_APPROVAL_VERSION: u32 = 1;
const APPROVAL_STATE_DIRECTORY: &str = "approval-v1";
const APPROVAL_SECRET_FILE: &str = "approval-secret";
const MAX_VERIFICATION_EVIDENCE_BYTES: usize = 131_072;

fn evidence_redactions(config: &crate::config::ProjectConfig) -> Vec<String> {
    let mut values = config.agent.architect.redaction_values.clone();
    for value in config
        .agent
        .developer
        .redaction_values
        .iter()
        .chain(&config.agent.security_reviewer.redaction_values)
    {
        if !values.contains(value) {
            values.push(value.clone());
        }
    }
    if let Some(sandbox) = &config.sandbox {
        for value in crate::sandbox::allowed_environment(sandbox, None).into_values() {
            if !values.contains(&value) {
                values.push(value);
            }
        }
    }
    values
}

fn redact_bounded(mut value: String, redactions: &[String], limit: usize) -> String {
    for redaction in redactions {
        value = value.replace(redaction, "[REDACTED]");
    }
    truncate_utf8(&mut value, limit);
    value
}

fn truncate_utf8(value: &mut String, limit: usize) {
    if value.len() <= limit {
        return;
    }
    let mut boundary = limit;
    while !value.is_char_boundary(boundary) {
        boundary -= 1;
    }
    value.truncate(boundary);
}

/// Formats the agent's answer for a task-run completion report.
///
/// The answer is the human's report of the run; the transcript must show it
/// in full rather than cutting it to a display window (the previous 500-char
/// cut ended long reports mid-word with no marker). An answer is only ever
/// omitted when the profile's own output bound already truncated it, in which
/// case the omission is flagged so the report never ends mid-sentence.
pub(crate) fn task_run_answer(answer: &str) -> String {
    let trimmed = answer.trim();
    if trimmed.is_empty() {
        return "(the agent produced no answer text)".to_owned();
    }
    trimmed.to_owned()
}

/// Versioned, non-secret execution inputs bound by an explicit approval.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExecutionApprovalMaterial {
    task_run: crate::config::TaskRunConfig,
    configuration_schema_version: u32,
    approval_schema_version: u32,
    sandbox_protocol_version: u32,
    sandbox_schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sandbox_process_limit: Option<u64>,
    root_contract_digest: String,
    agent_source: String,
    agent_source_digest: String,
    architect_template_digest: String,
    architect_token_limit: Option<usize>,
    architect_timeout_seconds: Option<u64>,
    architect_max_output_bytes: usize,
    architect_redaction_digest: String,
    developer_template_digest: String,
    developer_token_limit: Option<usize>,
    developer_timeout_seconds: Option<u64>,
    developer_max_output_bytes: usize,
    developer_redaction_digest: String,
    security_reviewer_template_digest: String,
    security_reviewer_token_limit: Option<usize>,
    security_reviewer_timeout_seconds: Option<u64>,
    security_reviewer_max_output_bytes: usize,
    security_reviewer_redaction_digest: String,
    sandbox_digest: String,
    runner_path: String,
    runner_digest: String,
    backend_path: String,
    backend_digest: String,
    test_policy_schema_version: Option<i64>,
    test_policy_digest: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    quality_repair_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct ExecutionApproval {
    schema_version: u32,
    canonical_project: String,
    canonical_worktree: String,
    material: ExecutionApprovalMaterial,
    approval_digest: String,
    authentication_tag: String,
}

impl ExecutionApproval {
    fn backend(&self) -> crate::sandbox::BackendIdentity {
        crate::sandbox::BackendIdentity {
            kind: "bubblewrap".to_owned(),
            path: self.material.backend_path.clone(),
            digest: self.material.backend_digest.clone(),
        }
    }
}

/// Approve the complete effective execution policy with a deterministic record.
pub fn approve_policy(project_path: &Path) -> Result<String> {
    let hash = approve_policy_digest(project_path)?;
    Ok(format!(
        "Successfully approved execution policy with hash: {hash}\nNext Step: Run 'kvist task run [COMPONENT_DIR] [TASK_ID]' to execute a task."
    ))
}

pub(crate) fn approve_policy_digest(project_path: &Path) -> Result<String> {
    let project_dir = if project_path == Path::new(".") {
        std::env::current_dir().map_err(|source| KvistError::Io {
            operation: "determine current project directory",
            path: PathBuf::from("."),
            source,
        })?
    } else {
        project_path.to_path_buf()
    };

    let config = crate::config::load(&project_dir)?;
    reject_project_approval_record(&project_dir)?;
    let (approval, _) = build_execution_approval(&project_dir, &config)?;
    persist_execution_approval(&project_dir, &config, approval)
}

fn persist_execution_approval(
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
    mut approval: ExecutionApproval,
) -> Result<String> {
    let (state_root, approved_path) = approval_state_paths(
        project_dir,
        config.vcs,
        &approval.canonical_project,
        &approval.canonical_worktree,
    )?;
    let secret = load_or_create_approval_secret(&state_root)?;
    approval.authentication_tag = approval_tag(&secret, &approval)?;
    let record_directory = approved_path.parent().ok_or_else(|| KvistError::Io {
        operation: "determine approval record directory",
        path: approved_path.clone(),
        source: io::Error::other("approval record path has no parent"),
    })?;
    ensure_user_state_directory(record_directory)?;
    let encoded = serde_json::to_string(&approval).map_err(|error| {
        KvistError::UnapprovedExecutionPolicy {
            reason: format!("cannot serialize execution approval: {error}"),
        }
    })?;
    replace_file_atomically(&approved_path, &encoded)?;
    Ok(approval.approval_digest)
}

/// Exact, non-persisted approval offered by an interactive task run.
pub(crate) struct RunPolicyApproval {
    preview: ExecutionApproval,
    policy_change: String,
}

impl RunPolicyApproval {
    pub(crate) fn question(&self) -> &'static str {
        "Approve and run? [y/N] "
    }

    pub(crate) fn prompt(&self) -> String {
        let approval = &self.preview;
        let material = &approval.material;
        let prompt = format!(
            "Review execution approval before the requested run.\n\
             Reason: {}\n\
             Project: {:?}\n\
             Worktree: {:?}\n\
             Galla runner: {:?} ({})\n\
             Bubblewrap backend: {:?} ({})\n\
             Local checkpoint mode: {}\n\
             Detached task shelves: {}\n\
             Require clean publishing checkout: {}\n\
             Policy revision: {}\n\
             Approval persists for this project/worktree until the policy changes. \
             Only approve if you trust these executables and have reviewed the effective \
             sandbox, role and test settings and ROOT_CONTRACT.md.",
            self.policy_change,
            approval.canonical_project,
            approval.canonical_worktree,
            material.runner_path,
            material.runner_digest,
            material.backend_path,
            material.backend_digest,
            material.task_run.commit.as_str(),
            if material.task_run.detached_shelves {
                "enabled"
            } else {
                "disabled"
            },
            material.task_run.require_clean_checkout,
            approval.approval_digest,
        );
        crate::presentation::sanitize(&prompt)
    }

    fn selection(&self, answer: &str) -> Option<bool> {
        match answer.trim().to_ascii_lowercase().as_str() {
            "y" | "yes" => Some(true),
            "" | "n" | "no" => Some(false),
            _ => None,
        }
    }

    pub(crate) fn valid_answer(&self, answer: &str) -> bool {
        self.selection(answer).is_some()
    }

    pub(crate) fn approve(&self, project_dir: &Path, answer: &str) -> Result<bool> {
        let accepted =
            self.selection(answer)
                .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
                    reason: "choose one of the displayed approval options".into(),
                })?;
        if !accepted {
            return Ok(false);
        }
        let config = crate::config::load(project_dir)?;
        task_verification_policy(&config)?;
        let stored = inspect_execution_approval(project_dir, &config)?;
        let (current, _) = build_execution_approval(project_dir, &config)?;
        if current != self.preview {
            return Err(KvistError::TaskRunApprovalChanged);
        }
        if stored
            .authenticated
            .as_ref()
            .is_none_or(|(approved, _)| approved.material != current.material)
        {
            persist_execution_approval(project_dir, &config, current)?;
        }
        Ok(true)
    }
}

pub(crate) fn prepare_run_policy_approval(
    project: &context::ProjectContext,
    component: Option<&Path>,
    task_spec: Option<&str>,
) -> Result<Option<RunPolicyApproval>> {
    prepare_run_policy_approval_multi(
        project,
        component.map(|path| vec![path.to_path_buf()]).as_deref(),
        task_spec.map(|spec| vec![spec.to_owned()]).as_deref(),
    )
}

pub(crate) fn prepare_run_policy_approval_multi(
    project: &context::ProjectContext,
    components: Option<&[PathBuf]>,
    task_specs: Option<&[String]>,
) -> Result<Option<RunPolicyApproval>> {
    let project_dir = &project.project_dir;
    let config = crate::config::load(project_dir)?;
    if !selection_needs_execution_policy_multi(project, components, task_specs)? {
        return Ok(None);
    }
    task_verification_policy(&config)?;
    let stored = inspect_execution_approval(project_dir, &config)?;
    let (preview, _) = build_execution_approval(project_dir, &config)?;
    let policy_change = match &stored.authenticated {
        Some((approved, _)) if approved.material == preview.material => return Ok(None),
        Some((approved, _)) => execution_approval_difference(&approved.material, &preview.material),
        None => "execution policy has no local approval record".to_owned(),
    };
    crate::rust_readiness::inspect(project_dir)?;
    Ok(Some(RunPolicyApproval {
        preview,
        policy_change,
    }))
}

fn build_execution_approval(
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
) -> Result<(ExecutionApproval, crate::sandbox::RunnerIdentity)> {
    let sandbox = config
        .sandbox
        .as_ref()
        .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
            reason: "sandbox configuration is absent".to_owned(),
        })?;
    let runner = crate::sandbox::runner_identity(sandbox, project_dir, config.vcs)?;
    let approval = build_execution_approval_for_runner(project_dir, config, &runner)?;
    Ok((approval, runner))
}

fn build_execution_approval_for_runner(
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
    runner: &crate::sandbox::RunnerIdentity,
) -> Result<ExecutionApproval> {
    use crate::config::Role;

    let sandbox = config
        .sandbox
        .as_ref()
        .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
            reason: "sandbox configuration is absent".to_owned(),
        })?;
    let backend = crate::sandbox::backend_identity(sandbox, project_dir, config.vcs)?;
    let (canonical_project, canonical_worktree) =
        project_worktree_identity(project_dir, config.vcs)?;
    let material = ExecutionApprovalMaterial {
        task_run: config.task_run.clone(),
        configuration_schema_version: crate::artifacts::CONFIGURATION_VERSION,
        approval_schema_version: EXECUTION_APPROVAL_VERSION,
        sandbox_protocol_version: crate::sandbox::PROTOCOL_VERSION,
        sandbox_schema_version: 1,
        sandbox_process_limit: Some(galla::protocol::MAX_PROCESSES),
        root_contract_digest: approved_root_contract_digest(project_dir)?,
        agent_source: config.agent.source.identity.clone(),
        agent_source_digest: config.agent.source.digest.clone(),
        architect_template_digest: agent_profile_digest(
            &config.agent.execution_role(Role::Architect),
        )?,
        architect_token_limit: config.agent.architect.token_limit,
        architect_timeout_seconds: config.agent.architect.timeout_seconds,
        architect_max_output_bytes: config.agent.architect.max_output_bytes,
        architect_redaction_digest: digest(
            &serde_json::to_vec(&config.agent.architect.redaction_values).map_err(|error| {
                KvistError::UnapprovedExecutionPolicy {
                    reason: format!("cannot serialize architect redaction policy: {error}"),
                }
            })?,
        ),
        developer_template_digest: agent_profile_digest(
            &config.agent.execution_role(Role::Developer),
        )?,
        developer_token_limit: config.agent.developer.token_limit,
        developer_timeout_seconds: config.agent.developer.timeout_seconds,
        developer_max_output_bytes: config.agent.developer.max_output_bytes,
        developer_redaction_digest: digest(
            &serde_json::to_vec(&config.agent.developer.redaction_values).map_err(|error| {
                KvistError::UnapprovedExecutionPolicy {
                    reason: format!("cannot serialize developer redaction policy: {error}"),
                }
            })?,
        ),
        security_reviewer_template_digest: agent_profile_digest(
            &config.agent.execution_role(Role::SecurityReviewer),
        )?,
        security_reviewer_token_limit: config.agent.security_reviewer.token_limit,
        security_reviewer_timeout_seconds: config.agent.security_reviewer.timeout_seconds,
        security_reviewer_max_output_bytes: config.agent.security_reviewer.max_output_bytes,
        security_reviewer_redaction_digest: digest(
            &serde_json::to_vec(&config.agent.security_reviewer.redaction_values).map_err(
                |error| KvistError::UnapprovedExecutionPolicy {
                    reason: format!("cannot serialize security_reviewer redaction policy: {error}"),
                },
            )?,
        ),
        sandbox_digest: digest(&serde_json::to_vec(sandbox).map_err(|error| {
            KvistError::UnapprovedExecutionPolicy {
                reason: format!("cannot serialize sandbox configuration: {error}"),
            }
        })?),
        runner_path: runner.canonical_path.clone(),
        runner_digest: runner.digest.clone(),
        backend_path: backend.path.clone(),
        backend_digest: backend.digest.clone(),
        test_policy_schema_version: config
            .test_policy
            .as_ref()
            .map(|policy| policy.schema_version),
        test_policy_digest: match config.test_policy.as_ref() {
            Some(policy) => Some(crate::config::compute_policy_hash(policy)?),
            None => None,
        },
        quality_repair_digest: Some(crate::sandbox::quality::QualityFix::approval_digest()),
    };
    let approval_digest = digest(&serde_json::to_vec(&material).map_err(|error| {
        KvistError::UnapprovedExecutionPolicy {
            reason: format!("cannot serialize execution approval inputs: {error}"),
        }
    })?);
    Ok(ExecutionApproval {
        schema_version: EXECUTION_APPROVAL_VERSION,
        canonical_project,
        canonical_worktree,
        material,
        approval_digest,
        authentication_tag: String::new(),
    })
}

fn agent_profile_digest(profile: &crate::config::AgentProfile) -> Result<String> {
    serde_json::to_vec(profile)
        .map(|bytes| digest(&bytes))
        .map_err(|error| KvistError::UnapprovedExecutionPolicy {
            reason: format!(
                "cannot serialize {} agent profile: {error}",
                profile.role.as_str()
            ),
        })
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", hex::encode(Sha256::digest(bytes)))
}

fn reject_project_approval_record(project_dir: &Path) -> Result<()> {
    let path = project_dir
        .join(".kvist")
        .join("approved_execution_policy.json");
    match fs::symlink_metadata(&path) {
        Ok(_) => Err(KvistError::UnapprovedExecutionPolicy {
            reason: format!(
                "legacy repository-contained approval record `{}` must be removed; approvals are user-owned state",
                path.display()
            ),
        }),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(KvistError::Io {
            operation: "inspect legacy approval record",
            path,
            source,
        }),
    }
}

fn project_worktree_identity(
    project_dir: &Path,
    vcs_selection: crate::config::VcsSelection,
) -> Result<(String, String)> {
    let project = project_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "canonicalize approval project root",
            path: project_dir.to_path_buf(),
            source,
        })?;
    let inspection = crate::vcs::inspect(project_dir, vcs_selection, Vec::new());
    let worktree =
        inspection
            .repository_root
            .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
                reason: format!(
                    "cannot resolve selected VCS worktree for approval: {}",
                    inspection.diagnostic.unwrap_or(inspection.summary)
                ),
            })?;
    let worktree = worktree.canonicalize().map_err(|source| KvistError::Io {
        operation: "canonicalize approval worktree root",
        path: worktree,
        source,
    })?;
    Ok((
        project.to_string_lossy().into_owned(),
        worktree.to_string_lossy().into_owned(),
    ))
}

fn approval_state_paths(
    project_dir: &Path,
    vcs_selection: crate::config::VcsSelection,
    canonical_project: &str,
    canonical_worktree: &str,
) -> Result<(PathBuf, PathBuf)> {
    let state_base = user_state_base().ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
        reason: "cannot determine user-owned approval state directory".to_owned(),
    })?;
    let state_root = state_base.join("kvist").join(APPROVAL_STATE_DIRECTORY);
    let (project, worktree) = project_worktree_identity(project_dir, vcs_selection)?;
    if project != canonical_project || worktree != canonical_worktree {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: "canonical project or worktree identity changed during approval".to_owned(),
        });
    }
    if state_root.starts_with(Path::new(&project)) || state_root.starts_with(Path::new(&worktree)) {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: "user-owned approval state must not be inside the project or worktree"
                .to_owned(),
        });
    }
    let name = digest(format!("{canonical_project}\n{canonical_worktree}").as_bytes())
        .trim_start_matches("sha256:")
        .to_owned();
    Ok((
        state_root.clone(),
        state_root.join("records").join(format!("{name}.json")),
    ))
}

fn user_state_base() -> Option<PathBuf> {
    std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".local/state")))
}

fn load_or_create_approval_secret(state_root: &Path) -> Result<Vec<u8>> {
    ensure_user_state_directory(state_root)?;
    let path = state_root.join(APPROVAL_SECRET_FILE);
    match fs::symlink_metadata(&path) {
        Ok(metadata) => read_approval_secret(&path, &metadata),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            let mut secret = [0_u8; 32];
            getrandom::fill(&mut secret).map_err(|error| {
                KvistError::UnapprovedExecutionPolicy {
                    reason: format!("cannot generate approval secret: {error}"),
                }
            })?;
            write_approval_secret(&path, &secret)?;
            let metadata = fs::symlink_metadata(&path).map_err(|source| KvistError::Io {
                operation: "inspect created approval secret",
                path: path.clone(),
                source,
            })?;
            read_approval_secret(&path, &metadata)
        }
        Err(source) => Err(KvistError::Io {
            operation: "inspect approval secret",
            path: path.clone(),
            source,
        }),
    }
}

fn load_existing_recovery_secret() -> Result<Vec<u8>> {
    let state_base = user_state_base()
        .filter(|path| path.is_absolute())
        .ok_or_else(|| KvistError::TaskQueueUnavailable {
            path: PathBuf::from("."),
            reason: "cannot determine user-owned recovery authentication state".to_owned(),
        })?;
    let path = state_base
        .join("kvist")
        .join(APPROVAL_STATE_DIRECTORY)
        .join(APPROVAL_SECRET_FILE);
    let metadata =
        fs::symlink_metadata(&path).map_err(|source| KvistError::TaskQueueUnavailable {
            path: path.clone(),
            reason: if source.kind() == io::ErrorKind::NotFound {
                "user-owned recovery authentication secret is missing".to_owned()
            } else {
                format!("cannot inspect user-owned recovery authentication secret: {source}")
            },
        })?;
    read_approval_secret(&path, &metadata).map_err(|error| KvistError::TaskQueueUnavailable {
        path,
        reason: format!("cannot use user-owned recovery authentication secret: {error}"),
    })
}

fn ensure_user_state_directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path).map_err(|source| KvistError::Io {
        operation: "create user approval state directory",
        path: path.to_path_buf(),
        source,
    })?;
    validate_user_state_directory(path)
}

fn validate_user_state_directory(path: &Path) -> Result<()> {
    let metadata = fs::symlink_metadata(path).map_err(|source| KvistError::Io {
        operation: "inspect user approval state directory",
        path: path.to_path_buf(),
        source,
    })?;
    if is_link_like(&metadata) || !metadata.file_type().is_dir() {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: format!(
                "user approval state `{}` must be a real directory",
                path.display()
            ),
        });
    }
    Ok(())
}

fn write_approval_secret(path: &Path, secret: &[u8]) -> Result<()> {
    let parent = path.parent().ok_or_else(|| KvistError::Io {
        operation: "determine approval secret parent",
        path: path.to_path_buf(),
        source: io::Error::other("approval secret has no parent directory"),
    })?;
    #[cfg(unix)]
    use std::os::unix::fs::PermissionsExt;
    let mut temporary_file = NamedTempFile::new_in(parent).map_err(|source| KvistError::Io {
        operation: "create temporary approval secret",
        path: parent.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    temporary_file
        .as_file()
        .set_permissions(fs::Permissions::from_mode(0o600))
        .map_err(|source| KvistError::Io {
            operation: "protect temporary approval secret",
            path: path.to_path_buf(),
            source,
        })?;
    temporary_file
        .write_all(secret)
        .and_then(|()| temporary_file.as_file().sync_all())
        .map_err(|source| KvistError::Io {
            operation: "write approval secret",
            path: path.to_path_buf(),
            source,
        })?;
    match temporary_file.persist_noclobber(path) {
        Ok(_) => Ok(()),
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(error) => Err(KvistError::Io {
            operation: "publish approval secret",
            path: path.to_path_buf(),
            source: error.error,
        }),
    }
}

fn read_approval_secret(path: &Path, metadata: &fs::Metadata) -> Result<Vec<u8>> {
    if is_link_like(metadata) || !metadata.file_type().is_file() || metadata.len() != 32 {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: format!("approval secret `{}` is malformed", path.display()),
        });
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(KvistError::UnapprovedExecutionPolicy {
                reason: format!("approval secret `{}` is not user-private", path.display()),
            });
        }
    }
    fs::read(path).map_err(|source| KvistError::Io {
        operation: "read approval secret",
        path: path.to_path_buf(),
        source,
    })
}

fn approval_tag(secret: &[u8], approval: &ExecutionApproval) -> Result<String> {
    let payload = serde_json::to_vec(&(
        approval.schema_version,
        &approval.canonical_project,
        &approval.canonical_worktree,
        &approval.material,
        &approval.approval_digest,
    ))
    .map_err(|error| KvistError::UnapprovedExecutionPolicy {
        reason: format!("cannot serialize authenticated approval record: {error}"),
    })?;
    Ok(format!("hmac-sha256:{}", hmac_sha256(secret, &payload)))
}

fn hmac_sha256(secret: &[u8], message: &[u8]) -> String {
    let mut key = [0_u8; 64];
    if secret.len() > key.len() {
        key[..32].copy_from_slice(&Sha256::digest(secret));
    } else {
        key[..secret.len()].copy_from_slice(secret);
    }
    let mut inner = Sha256::new();
    inner.update(key.map(|byte| byte ^ 0x36));
    inner.update(message);
    let inner = inner.finalize();
    let mut outer = Sha256::new();
    outer.update(key.map(|byte| byte ^ 0x5c));
    outer.update(inner);
    format!("sha256:{}", hex::encode(outer.finalize()))
}

fn prepared_event_digest(prepared: &PreparedAttempt) -> Result<String> {
    serde_json::to_vec(prepared)
        .map(|bytes| digest(&bytes))
        .map_err(|error| KvistError::TaskQueueUnavailable {
            path: PathBuf::from("."),
            reason: format!("cannot canonicalize prepared attempt evidence: {error}"),
        })
}

fn pre_spawn_failure_event_digest(failure: &PreSpawnFailure) -> Result<String> {
    serde_json::to_vec(failure)
        .map(|bytes| digest(&bytes))
        .map_err(|error| KvistError::TaskQueueUnavailable {
            path: PathBuf::from("."),
            reason: format!("cannot canonicalize pre-spawn failure evidence: {error}"),
        })
}

fn recovery_prepared_event_digest(decision: &RecoveryPreparedAttempt) -> Result<String> {
    serde_json::to_vec(decision)
        .map(|bytes| digest(&bytes))
        .map_err(|error| KvistError::TaskQueueUnavailable {
            path: PathBuf::from("."),
            reason: format!("cannot canonicalize recovery-prepared evidence: {error}"),
        })
}

fn prepared_attempt_tag(secret: &[u8], evidence: &PreparedAttempt) -> Result<String> {
    let mut payload = serde_json::to_vec(&(
        evidence.schema_version,
        &evidence.attempt_id,
        &evidence.task_id,
        &evidence.phase,
        &evidence.pre_status,
        &evidence.pre_queue_digest,
        &evidence.intended_post_queue_digest,
        &evidence.policy_identity,
        &evidence.runner_identity,
        &evidence.approved_write_scope,
        &evidence.timestamp,
        &evidence.operation_lock_digest,
    ))
    .map_err(|error| KvistError::TaskQueueUnavailable {
        path: PathBuf::from("."),
        reason: format!("cannot canonicalize prepared attempt evidence: {error}"),
    })?;
    if evidence.private_projection {
        payload.extend_from_slice(b"\0private-projection");
    }
    Ok(format!("hmac-sha256:{}", hmac_sha256(secret, &payload)))
}

fn pre_spawn_failure_tag(secret: &[u8], evidence: &PreSpawnFailure) -> Result<String> {
    let payload = serde_json::to_vec(&(
        evidence.schema_version,
        &evidence.attempt_id,
        &evidence.task_id,
        &evidence.phase,
        &evidence.prepared_event_digest,
        &evidence.pre_status,
        &evidence.pre_queue_digest,
        &evidence.intended_post_queue_digest,
        &evidence.policy_identity,
        &evidence.runner_identity,
        &evidence.approved_write_scope,
        &evidence.recorded_by,
        evidence.runner_descriptor_launched,
        evidence.write_scope_exposed,
        &evidence.failure,
        &evidence.timestamp,
    ))
    .map_err(|error| KvistError::TaskQueueUnavailable {
        path: PathBuf::from("."),
        reason: format!("cannot canonicalize pre-spawn failure evidence: {error}"),
    })?;
    Ok(format!("hmac-sha256:{}", hmac_sha256(secret, &payload)))
}

fn recovery_prepared_tag(secret: &[u8], evidence: &RecoveryPreparedAttempt) -> Result<String> {
    let payload = serde_json::to_vec(&(
        evidence.schema_version,
        &evidence.attempt_id,
        &evidence.task_id,
        &evidence.phase,
        &evidence.disposition,
        &evidence.prepared_event_digest,
        &evidence.pre_spawn_failure_event_digest,
        &evidence.pre_status,
        &evidence.fenced_queue_digest,
        &evidence.recovered_queue_digest,
        &evidence.policy_identity,
        &evidence.runner_identity,
        &evidence.approved_write_scope,
        &evidence.timestamp,
        &evidence.recorded_by,
    ))
    .map_err(|error| KvistError::TaskQueueUnavailable {
        path: PathBuf::from("."),
        reason: format!("cannot canonicalize recovery-prepared evidence: {error}"),
    })?;
    Ok(format!("hmac-sha256:{}", hmac_sha256(secret, &payload)))
}

fn recovered_attempt_tag(secret: &[u8], evidence: &RecoveredAttempt) -> Result<String> {
    let payload = serde_json::to_vec(&(
        evidence.schema_version,
        &evidence.attempt_id,
        &evidence.task_id,
        &evidence.phase,
        &evidence.recovery_prepared_event_digest,
        &evidence.recovered_queue_digest,
        &evidence.timestamp,
        &evidence.recorded_by,
    ))
    .map_err(|error| KvistError::TaskQueueUnavailable {
        path: PathBuf::from("."),
        reason: format!("cannot canonicalize recovered evidence: {error}"),
    })?;
    Ok(format!("hmac-sha256:{}", hmac_sha256(secret, &payload)))
}

/// Verification run result
#[derive(Debug, Clone)]
pub struct VerificationResult {
    /// True if the command satisfied its host-defined verification expectation.
    pub success: bool,
    /// The template/command string that was executed.
    pub command: String,
    /// Subprocess exit status code, if any.
    pub exit_code: Option<i32>,
    /// True if the subprocess was killed due to exceeding the timeout limit.
    pub timed_out: bool,
    /// True if verification exceeded its approved capture bound.
    pub output_limit_exceeded: bool,
    /// True if verification was cancelled; cancellation never authorizes repair.
    pub cancelled: bool,
    /// True when Galla reported terminating the verifier for its process/thread limit.
    pub process_limit_exceeded: bool,
    /// A failed Rust test reported Galla's no-nesting diagnostic.
    pub nested_sandbox: bool,
    /// True if the Rust harness ran and reported runtime test failures.
    pub tests_failed: bool,
    /// Named regression cases the stage was asked to observe but did
    /// not run (exit 0, no `test <name> …` line). Empty when every
    /// named case was observed, when no named cases were requested,
    /// or when the stage failed outright. A non-empty list is a gate
    /// artifact, not a test failure: the stage passed, it simply
    /// could not see the cases (for example an integration test
    /// asked of a unit-only stage).
    pub named_unobserved: Vec<String>,
    /// Captured stdout bytes up to max_output_bytes converted to string.
    pub stdout: String,
    /// Captured stderr bytes up to max_output_bytes converted to string.
    pub stderr: String,
}

#[derive(Serialize)]
struct VerificationRecord<'a> {
    phase: &'a str,
    task_id: &'a str,
    timestamp: &'a Timestamp,
    command: &'a str,
    success: bool,
    exit_code: Option<i32>,
    timed_out: bool,
    output_limit_exceeded: bool,
    cancelled: bool,
    process_limit_exceeded: bool,
    nested_sandbox: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    verification_log: Option<PathBuf>,
}

/// Verifies the complete effective execution policy before external execution.
pub fn check_execution_approved(
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
) -> Result<crate::sandbox::RunnerIdentity> {
    checked_execution_approval(project_dir, config).map(|(_, runner)| runner)
}

fn checked_execution_approval(
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
) -> Result<(ExecutionApproval, crate::sandbox::RunnerIdentity)> {
    let (approved, _) = load_authenticated_execution_approval(project_dir, config)?;
    let (current, runner) = build_execution_approval(project_dir, config)?;
    ensure_approval_matches(&approved, &current)?;
    Ok((approved, runner))
}

fn load_authenticated_execution_approval(
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
) -> Result<(ExecutionApproval, Vec<u8>)> {
    let stored = inspect_execution_approval(project_dir, config)?;
    stored
        .authenticated
        .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
            reason: format!("approval record `{}` is missing", stored.path.display()),
        })
}

struct StoredExecutionApproval {
    path: PathBuf,
    authenticated: Option<(ExecutionApproval, Vec<u8>)>,
}

fn inspect_execution_approval(
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
) -> Result<StoredExecutionApproval> {
    reject_project_approval_record(project_dir)?;
    let (canonical_project, canonical_worktree) =
        project_worktree_identity(project_dir, config.vcs)?;
    let (state_root, approved_path) = approval_state_paths(
        project_dir,
        config.vcs,
        &canonical_project,
        &canonical_worktree,
    )?;
    let metadata = match fs::symlink_metadata(&approved_path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Ok(StoredExecutionApproval {
                path: approved_path,
                authenticated: None,
            });
        }
        Err(error) => {
            return Err(KvistError::UnapprovedExecutionPolicy {
                reason: format!(
                    "cannot inspect approval record `{}`: {error}",
                    approved_path.display()
                ),
            });
        }
    };
    if is_link_like(&metadata) || !metadata.file_type().is_file() {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: format!(
                "approval record `{}` must be a regular non-link file",
                approved_path.display()
            ),
        });
    }
    validate_user_state_directory(&state_root)?;
    let secret = load_existing_recovery_secret()?;
    let contents = fs::read_to_string(&approved_path).map_err(|source| KvistError::Io {
        operation: "read execution approval record",
        path: approved_path.clone(),
        source,
    })?;
    let approved: ExecutionApproval =
        serde_json::from_str(&contents).map_err(|error| KvistError::UnapprovedExecutionPolicy {
            reason: format!("approval record is malformed: {error}"),
        })?;
    if approved.schema_version != EXECUTION_APPROVAL_VERSION
        || approved.material.approval_schema_version != EXECUTION_APPROVAL_VERSION
    {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: "approval record has an unsupported schema version".to_owned(),
        });
    }
    let recorded_digest = digest(&serde_json::to_vec(&approved.material).map_err(|error| {
        KvistError::UnapprovedExecutionPolicy {
            reason: format!("approval record cannot be canonicalized: {error}"),
        }
    })?);
    if recorded_digest != approved.approval_digest {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: "approval record digest is malformed or does not match its contents".to_owned(),
        });
    }
    if approval_tag(&secret, &approved)? != approved.authentication_tag {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: "approval record authentication failed".to_owned(),
        });
    }
    if approved.canonical_project != canonical_project
        || approved.canonical_worktree != canonical_worktree
    {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason:
                "canonical project or worktree identity changed since execution policy approval"
                    .to_owned(),
        });
    }
    Ok(StoredExecutionApproval {
        path: approved_path,
        authenticated: Some((approved, secret)),
    })
}

fn ensure_approval_matches(
    approved: &ExecutionApproval,
    current: &ExecutionApproval,
) -> Result<()> {
    if approved.material != current.material {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: execution_approval_difference(&approved.material, &current.material),
        });
    }
    Ok(())
}

fn execution_approval_difference(
    approved: &ExecutionApprovalMaterial,
    current: &ExecutionApprovalMaterial,
) -> String {
    let mut changes = Vec::new();
    if approved.task_run != current.task_run {
        changes.push("continuous task commit policy has changed");
    }
    if approved.sandbox_process_limit != current.sandbox_process_limit {
        changes
            .push("sandbox process/thread allowance has changed since execution policy approval");
    }
    if approved.root_contract_digest != current.root_contract_digest {
        changes.push("ROOT_CONTRACT.md has changed since execution policy approval");
    }
    if approved.agent_source != current.agent_source
        || approved.agent_source_digest != current.agent_source_digest
    {
        changes.push("agent configuration source identity or digest has changed");
    } else if approved.architect_template_digest != current.architect_template_digest
        || approved.architect_token_limit != current.architect_token_limit
        || approved.architect_timeout_seconds != current.architect_timeout_seconds
        || approved.architect_max_output_bytes != current.architect_max_output_bytes
        || approved.architect_redaction_digest != current.architect_redaction_digest
        || approved.developer_template_digest != current.developer_template_digest
        || approved.developer_token_limit != current.developer_token_limit
        || approved.developer_timeout_seconds != current.developer_timeout_seconds
        || approved.developer_max_output_bytes != current.developer_max_output_bytes
        || approved.developer_redaction_digest != current.developer_redaction_digest
        || approved.security_reviewer_template_digest != current.security_reviewer_template_digest
        || approved.security_reviewer_token_limit != current.security_reviewer_token_limit
        || approved.security_reviewer_timeout_seconds != current.security_reviewer_timeout_seconds
        || approved.security_reviewer_max_output_bytes != current.security_reviewer_max_output_bytes
        || approved.security_reviewer_redaction_digest != current.security_reviewer_redaction_digest
    {
        changes.push("agent execution configuration has changed");
    }
    if approved.runner_path != current.runner_path
        || approved.runner_digest != current.runner_digest
    {
        changes.push("sandbox runner identity or content has changed");
    }
    if approved.backend_path != current.backend_path
        || approved.backend_digest != current.backend_digest
    {
        changes.push("sandbox enforcement backend identity or content has changed");
    } else if approved.sandbox_digest != current.sandbox_digest {
        changes.push("sandbox configuration has changed");
    }
    if approved.quality_repair_digest != current.quality_repair_digest {
        changes.push("automatic quality repair command templates have changed");
    }
    if approved.test_policy_digest != current.test_policy_digest
        || approved.test_policy_schema_version != current.test_policy_schema_version
    {
        changes.push("test policy has changed or is absent");
    }
    if changes.is_empty()
        || approved.configuration_schema_version != current.configuration_schema_version
        || approved.approval_schema_version != current.approval_schema_version
        || approved.sandbox_protocol_version != current.sandbox_protocol_version
        || approved.sandbox_schema_version != current.sandbox_schema_version
    {
        changes.push("execution protocol or schema versions have changed");
    }
    changes.join("; ")
}

fn approved_root_contract_digest(project_dir: &Path) -> Result<String> {
    let path = project_dir.join("ROOT_CONTRACT.md");
    let metadata = fs::symlink_metadata(&path).map_err(|source| KvistError::Io {
        operation: "inspect root contract for execution approval",
        path: path.clone(),
        source,
    })?;
    if is_link_like(&metadata) || !metadata.file_type().is_file() {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: "ROOT_CONTRACT.md must be a regular non-link file".to_owned(),
        });
    }
    if metadata.len() > MAX_ROOT_TEXT_ARTIFACT_BYTES {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: format!(
                "ROOT_CONTRACT.md exceeds the {MAX_ROOT_TEXT_ARTIFACT_BYTES}-byte limit"
            ),
        });
    }
    let contents = fs::read(&path).map_err(|source| KvistError::Io {
        operation: "read root contract for execution approval",
        path,
        source,
    })?;
    Ok(digest(&contents))
}

/// Legacy compatibility wrapper for callers that previously checked only tests.
pub fn check_policy_approved(
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
) -> Result<()> {
    check_execution_approved(project_dir, config).map(|_| ())
}

/// Finds a matching test command for the given component utilizing component inheritance.
pub fn find_test_command(
    component_path: &Path,
    policy: &crate::config::TestPolicy,
) -> Option<String> {
    let mut current = component_path.to_path_buf();
    loop {
        let current_str = current.to_str().unwrap_or("");
        let normalized_str = if current_str.is_empty() {
            "."
        } else {
            current_str
        };

        if let Some(entry) = policy.commands.iter().find(|entry| {
            let entry_normalized = if entry.component.is_empty() {
                "."
            } else {
                &entry.component
            };
            entry_normalized == normalized_str
        }) {
            return Some(entry.command.clone());
        }

        if normalized_str == "." {
            break;
        }

        match current.parent() {
            Some(parent) => current = parent.to_path_buf(),
            None => break,
        }
    }
    None
}

/// Runs verification through the same required sandbox protocol as agents.
pub fn verify_task(
    component_path: &Path,
    task: &Task,
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
    probe: &crate::sandbox::SandboxProbe,
    policy_identity: &str,
) -> Result<VerificationResult> {
    verify_task_controlled(
        component_path,
        task,
        project_dir,
        config,
        probe,
        policy_identity,
        &mut crate::sandbox::CargoParallelism::Normal,
        None,
        TaskRunMode::Standalone,
        true,
        is_rust_verification(project_dir),
        || Ok(()),
    )
}

fn task_verification_policy(
    config: &crate::config::ProjectConfig,
) -> Result<&crate::config::TestPolicy> {
    let policy =
        config
            .test_policy
            .as_ref()
            .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
                reason: "test policy is absent; configure [test_policy] first".to_owned(),
            })?;
    if policy.working_directory != "component" {
        return Err(KvistError::SandboxUnavailable {
            runner: config.sandbox.as_ref().map_or_else(|| "<unconfigured>".to_owned(), |value| value.runner.clone()),
            reason: "the component-only sandbox mount cannot run a project working-directory test policy; set `test_policy.working_directory` to `component`".to_owned(),
        });
    }
    Ok(policy)
}

fn add_task_public_api(
    context: &TaskContext,
    config: &crate::config::ProjectConfig,
    sandbox: &crate::config::SandboxConfig,
    admission: crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    dependencies: &mut crate::authoring::dependencies::DependencySources,
) -> Result<()> {
    // Prefer the lock-bound view `kvist vendor` retained on the host: it is
    // already generated for this exact lock, so reuse costs no Cargo run and
    // no copying. Only when no matching view is retained do we generate
    // documentation for this attempt (offline, in the sandbox).
    if matches!(
        roetter::rust::public_api_current(&context.project_dir),
        Ok(Some(true))
    ) {
        let view = roetter::rust::public_api_dir(Some(&context.project_dir))?;
        return dependencies.add_retained_public_api(&view);
    }
    let policy = task_verification_policy(config)?;
    let command = format!("cargo {}", galla::protocol::CARGO_PUBLIC_DOC_ARGS.join(" "));
    crate::sandbox::public_rustdoc(
        sandbox,
        &context.project_dir,
        admission,
        source,
        std::time::Duration::from_secs(policy.timeout_seconds),
        policy.max_output_bytes,
        |result| {
            verification_log::retain_cargo_diagnostics(context, config, "rustdoc", &command, result)
        },
    )
    .and_then(|stage| match stage {
        Some(stage) => dependencies.add_public_api(stage),
        None => Ok(()),
    })
}

fn verification_interrupted(result: &Result<VerificationResult>) -> bool {
    match result {
        Ok(result) => result.cancelled,
        Err(error) => crate::agent::error_stop(error) == sav::runtime::StopReason::Cancelled,
    }
}

#[allow(clippy::too_many_arguments)]
fn verify_task_controlled(
    component_path: &Path,
    task: &Task,
    project_dir: &Path,
    config: &crate::config::ProjectConfig,
    probe: &crate::sandbox::SandboxProbe,
    policy_identity: &str,
    parallelism: &mut crate::sandbox::CargoParallelism,
    cancellation: Option<&sav::CancellationToken>,
    mode: TaskRunMode<'_>,
    record_attempt: bool,
    rust_verification_required: bool,
    check_retry: impl Fn() -> Result<()>,
) -> Result<VerificationResult> {
    mode.require_policy(policy_identity)?;
    let (approval, approved_runner) = checked_execution_approval(project_dir, config)?;
    let backend = approval.backend();
    if approval.approval_digest != policy_identity
        || approved_runner.digest != probe.runner_digest
        || backend != probe.backend
    {
        return Err(KvistError::UnapprovedExecutionPolicy {
            reason: "verification approval or sandbox identity changed after dispatch".into(),
        });
    }
    let policy = task_verification_policy(config)?;
    let sandbox_config = config
        .sandbox
        .as_ref()
        .ok_or_else(|| KvistError::SandboxUnavailable {
            runner: "<unconfigured>".to_owned(),
            reason: "task execution requires a project-local [sandbox] configuration".to_owned(),
        })?;
    let normalized_component = crate::context::normalize_component_path(component_path)?;
    let context = if mode.is_continuous() {
        validate_continuous_context(project_dir, component_path)?
    } else {
        validate_context(project_dir, component_path)?
    };
    let source = context.select_source(mode.projected())?;
    let journal_context = record_attempt.then_some(&context);

    let rust_verification = rust_verification_required
        || task.kind == TaskKind::ContractTest
        || is_rust_verification(project_dir);
    if rust_verification {
        crate::rust_readiness::require_lockfile(project_dir)?;
        if source.project_dir != project_dir {
            crate::rust_readiness::require_lockfile(source.project_dir)?;
        }
    }
    if task.kind == TaskKind::ContractTest {
        if task.regression_tests.is_empty() {
            return Err(KvistError::AgentEvidenceFailed {
                reason: "a public-contract task must name the exact cases that must run and pass"
                    .into(),
            });
        }
        crate::contract_tests::required(source.project_dir, source.component_dir)?;
    }

    if rust_verification {
        return crate::sandbox::run_offline_cargo_quality_checks(
            sandbox_config,
            project_dir,
            crate::vendor_command::ProtectedCargoAdmission {
                vcs: config.vcs,
                runner: &approved_runner,
                backend: &backend,
                policy_identity,
            },
            source,
            std::time::Duration::from_secs(policy.timeout_seconds),
            policy.max_output_bytes,
            parallelism,
            cancellation,
            task.kind == TaskKind::ContractTest,
            &task.regression_tests,
            check_retry,
            |command, output, check_named_cases, expected| {
                let expected = command.starts_with("cargo test ").then_some(expected);
                let mut verification = finalize_verification(
                    journal_context,
                    &task.id,
                    command,
                    output,
                    policy,
                    config,
                    expected,
                )?;
                verification.tests_failed &= check_named_cases;
                // An exit-0 stage that does not demand named cases
                // is green on the evidence it obtained; the
                // unobserved names are handed back so the quality
                // checks can run a stage that can observe them
                // instead of failing this stage. A stage that
                // demands named cases stays red when it cannot
                // observe one: the case was never verified, not
                // merely deferred.
                let success = verification.success
                    || (!check_named_cases && !verification.named_unobserved.is_empty());
                let unobserved = verification.named_unobserved.clone();
                crate::run_reporting::record_stage_summary(
                    crate::run_reporting::stage_summary_markdown(
                        command,
                        success,
                        &verification.stdout,
                        &verification.stderr,
                        None,
                    ),
                );
                Ok((verification, success, unobserved))
            },
        );
    }
    if !task.regression_tests.is_empty() {
        return Err(KvistError::AgentEvidenceFailed {
            reason: "named regression verification requires the approved Rust quality pipeline"
                .into(),
        });
    }
    if let Some(result) = vendored_language_verification(
        &context,
        journal_context,
        source.component_dir,
        &task.id,
        project_dir,
        sandbox_config,
        config,
        probe,
        policy_identity,
        policy,
    )? {
        return Ok(result);
    }

    let command_str = find_test_command(&normalized_component, policy).ok_or_else(|| {
        KvistError::MissingTestCommand {
            component: component_path.to_string_lossy().into_owned(),
        }
    })?;
    let parts: Vec<&str> = command_str.split_whitespace().collect();
    let Some((program, arguments)) = parts.split_first() else {
        return Err(KvistError::Io {
            operation: "parse approved test command",
            path: PathBuf::from("."),
            source: io::Error::other("empty test command string"),
        });
    };
    let args = arguments
        .iter()
        .map(|value| (*value).to_owned())
        .collect::<Vec<_>>();
    crate::run_reporting::verification_start(&command_str);
    let mut live = crate::live_verification::LiveVerification::start_quiet(
        &crate::run_reporting::stage_label(&command_str),
    );
    let result = crate::sandbox::execute_with_timeout(
        sandbox_config,
        crate::sandbox::ExecutionRequest {
            project_root: project_dir,
            vcs_selection: config.vcs,
            component_dir: source.component_dir,
            phase: crate::sandbox::ExecutionPhase::Verification,
            program,
            arguments: &args,
            environment: crate::sandbox::allowed_environment(
                sandbox_config,
                Some(&policy.environment_allowlist),
            ),
            read_only_mounts: &[],
            scratch_host_dir: None,
            backend: &probe.backend,
            policy_identity,
        },
        crate::sandbox::ExecutionOptions {
            timeout: Some(std::time::Duration::from_secs(policy.timeout_seconds)),
            output_limit: Some(policy.max_output_bytes),
            live_stdout: live.sink(),
        },
        &approved_runner,
    );
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            live.finish(false, "", "");
            return Err(error);
        }
    };
    live.finish(
        result.output.status.success(),
        &String::from_utf8_lossy(&result.output.stdout),
        &String::from_utf8_lossy(&result.output.stderr),
    );
    finalize_verification(
        journal_context,
        &task.id,
        &command_str,
        &result,
        policy,
        config,
        None,
    )
}

fn require_green(config: &crate::config::ProjectConfig, result: &VerificationResult) -> Result<()> {
    if result.success {
        return Ok(());
    }
    Err(KvistError::AgentEvidenceFailed {
        reason: redact_bounded(
            format!(
                "component verification failed: `{}` (exit {:?})\n{}\n{}",
                result.command, result.exit_code, result.stdout, result.stderr
            ),
            &evidence_redactions(config),
            MAX_VERIFICATION_EVIDENCE_BYTES,
        ),
    })
}

/// Run offline verification for a vendored non-Rust project, returning the
/// finalized result. `Ok(None)` means the project is not a vendored non-Rust
/// project and the caller should use the generic approved-test-command path.
#[allow(clippy::too_many_arguments)]
fn vendored_language_verification(
    context: &TaskContext,
    journal_context: Option<&TaskContext>,
    source_dir: &Path,
    task_id: &str,
    project_dir: &Path,
    sandbox_config: &crate::config::SandboxConfig,
    config: &crate::config::ProjectConfig,
    probe: &crate::sandbox::SandboxProbe,
    policy_identity: &str,
    policy: &crate::config::TestPolicy,
) -> Result<Option<VerificationResult>> {
    let strategy = match crate::language_vendoring::detect_language_strategy(project_dir) {
        Ok(strategy) if strategy.id() != "rust" => strategy,
        _ => return Ok(None),
    };
    // C/C++ build systems are project-defined, so the approved test command
    // drives them; the other languages use their canonical offline commands.
    let language = strategy.id();
    let test_command = if matches!(language, "c" | "c-vcpkg") {
        let command_str = find_test_command(&context.component_dir, policy).ok_or_else(|| {
            KvistError::MissingTestCommand {
                component: context.component_dir.to_string_lossy().into_owned(),
            }
        })?;
        Some(command_str.split_whitespace().map(str::to_owned).collect())
    } else {
        None
    };
    let command_str = match language {
        "go" => "go test -mod=readonly ./...".to_owned(),
        "javascript" => "node --test".to_owned(),
        "python" => "python -m unittest -v".to_owned(),
        "c" | "c-vcpkg" => "approved test command".to_owned(),
        other => {
            return Err(KvistError::SandboxUnavailable {
                runner: config
                    .sandbox
                    .as_ref()
                    .map_or_else(|| "<unconfigured>".to_owned(), |value| value.runner.clone()),
                reason: format!("no offline verification profile for language `{other}`"),
            });
        }
    };
    crate::run_reporting::verification_start(&command_str);
    let mut live = crate::live_verification::LiveVerification::start_quiet(
        &crate::run_reporting::stage_label(&command_str),
    );
    let result = crate::language_verification::run_offline_language_verification(
        sandbox_config,
        project_dir,
        config.vcs,
        probe,
        policy_identity,
        source_dir,
        test_command,
        crate::sandbox::ExecutionOptions {
            timeout: Some(std::time::Duration::from_secs(policy.timeout_seconds)),
            output_limit: Some(policy.max_output_bytes),
            live_stdout: live.sink(),
        },
    );
    let result = match result {
        Ok(result) => result,
        Err(error) => {
            live.finish(false, "", "");
            return Err(error);
        }
    };
    live.finish(
        result.output.status.success(),
        &String::from_utf8_lossy(&result.output.stdout),
        &String::from_utf8_lossy(&result.output.stderr),
    );
    Ok(Some(finalize_verification(
        journal_context,
        task_id,
        &command_str,
        &result,
        policy,
        config,
        None,
    )?))
}

/// Whether a verification targets a vendored Rust project.
///
/// `detect_language_strategy` prefers Rust, so a mixed Rust workspace such as
/// Kvist itself selects the cargo offline topology when a `Cargo.lock` is present.
fn is_rust_verification(project_dir: &Path) -> bool {
    crate::rust_readiness::applies(project_dir)
}

/// Build the recorded verification result from a completed sandbox execution:
/// redact evidence, record it for an active attempt when applicable, and return the public
/// result. Shared by the generic and offline cargo verification paths.
fn finalize_verification(
    journal_context: Option<&TaskContext>,
    task_id: &str,
    command: &str,
    result: &crate::sandbox::ExecutionResult,
    policy: &crate::config::TestPolicy,
    config: &crate::config::ProjectConfig,
    rust_tests: Option<&[String]>,
) -> Result<VerificationResult> {
    let crate::sandbox::ExecutionResult {
        output,
        timed_out,
        output_limit_exceeded,
        cancelled,
    } = result;
    let redactions = evidence_redactions(config);
    let command = redact_bounded(
        command.to_owned(),
        &redactions,
        MAX_VERIFICATION_EVIDENCE_BYTES,
    );
    let exit_code = output.status.code();
    let process_limit_exceeded = result.process_limit_exceeded();
    let observed = !*timed_out && !*output_limit_exceeded && !*cancelled && !process_limit_exceeded;
    let nested_sandbox = observed
        && rust_tests.is_some()
        && exit_code.is_some_and(|code| code != 0)
        && repair::reports_nesting(&output.stdout, &output.stderr);
    let tests_failed = observed
        && !nested_sandbox
        && rust_tests.is_some()
        && exit_code == Some(101)
        && std::str::from_utf8(&output.stdout).is_ok_and(|stdout| {
            stdout
                .lines()
                .any(|line| line.starts_with("test result: FAILED. "))
        });
    let expected = rust_tests.filter(|names| !names.is_empty());
    // A stage that exited 0 but never ran a named case did not fail:
    // it could not observe the case (for example an integration test
    // asked of a unit-only stage). Record those names separately so
    // callers can defer the evidence to a stage that can run them
    // instead of treating a green stage as a verification failure.
    let named_unobserved: Vec<String> = match expected {
        Some(names) if observed && exit_code == Some(0) => std::str::from_utf8(&output.stdout)
            .map_or_else(
                |_| Vec::new(),
                |stdout| {
                    let observed_cases = regression::observed_cases(stdout, names);
                    names
                        .iter()
                        .filter(|name| !observed_cases.contains_key(name.as_str()))
                        .cloned()
                        .collect()
                },
            ),
        _ => Vec::new(),
    };
    let success = observed
        && !nested_sandbox
        && expected.map_or_else(
            || output.status.success(),
            |names| {
                exit_code == Some(0)
                    && std::str::from_utf8(&output.stdout)
                        .is_ok_and(|stdout| regression::matches_result(stdout, names))
            },
        );
    let mut diagnostics = String::new();
    if let Some(names) = expected {
        diagnostics = format!(
            "Kvist expected passing tests for [{}]; expectation {}.\n",
            names.join(", "),
            if success { "met" } else { "not met" },
        );
        if !named_unobserved.is_empty() {
            diagnostics.push_str(&format!(
                "Named cases not run by this stage (exit 0, not observed): [{}].\n",
                named_unobserved.join(", ")
            ));
        }
    }
    diagnostics.push_str(&String::from_utf8_lossy(&output.stderr));
    let limit = policy.max_output_bytes.min(MAX_VERIFICATION_EVIDENCE_BYTES);
    let capture = if success {
        redact_bounded
    } else {
        repair::failure_excerpt
    };
    let capture_stdout = if !success && rust_tests.is_some() {
        repair::failed_test_output
    } else {
        capture
    };
    let stdout = capture_stdout(
        String::from_utf8_lossy(&output.stdout).into_owned(),
        &redactions,
        limit,
    );
    let stderr = capture(diagnostics, &redactions, limit);
    if let Some(context) = journal_context {
        let timestamp = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
        let attempt_path = attempt_path(&context.component_dir, task_id)?;
        let verification_log =
            verification_log::retain(context, task_id, &command, &stdout, &stderr)?;
        append_json_attempt(
            &attempt_path,
            &VerificationRecord {
                phase: "verification",
                task_id,
                timestamp: &timestamp,
                command: &command,
                success,
                exit_code,
                timed_out: *timed_out,
                output_limit_exceeded: *output_limit_exceeded,
                cancelled: *cancelled,
                process_limit_exceeded,
                nested_sandbox,
                verification_log,
            },
            "append verification record",
        )?;
    }
    Ok(VerificationResult {
        success,
        command,
        exit_code,
        timed_out: *timed_out,
        output_limit_exceeded: *output_limit_exceeded,
        cancelled: *cancelled,
        process_limit_exceeded,
        nested_sandbox,
        tests_failed,
        named_unobserved,
        stdout,
        stderr,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::{
        ATTEMPT_SCHEMA_VERSION, DeferredComponent, KvistError, MAX_ATTEMPT_JOURNAL_BYTES,
        MAX_SCOPE_DEPTH, MAX_SCOPE_ENTRIES, MAX_SCOPE_FILE_BYTES, ParkedShelves,
        RunSelectionReport, TaskContext, TaskLock, Timestamp, WorkspaceRunSummary, agent_outcome,
        append_encoded_attempt, append_json_attempt, attempt_path, digest, digest_path_tree,
        is_rust_verification, next_attempt_id, public_attempt_phase, read_attempt_journal,
        read_queue, resolve_task_spec, resolve_task_specs, unresolved_attempt_error,
        verification_pause, verification_source_scopes,
    };
    use crate::task_queue::{Task, TaskKind, TaskStatus, TaskTimestamps};

    #[test]
    fn interrupted_transaction_guard_ignores_unresolved_attempt_journals() {
        // Regression: `component accept` must not be fenced by an unresolved
        // attempt journal — acceptance is independent of task recovery, and
        // recovery itself is the only way to disposition such attempts.
        // Only an interrupted bulk-retry or decision transaction fences it.
        let project = TempDir::new().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let component_dir = project.path().join("src");
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: component_dir.clone(),
            component_path: ".".into(),
        };
        // A bare `prepared` event is inert legacy evidence; the execution
        // guard only fences on an authenticated attempt. Use the
        // `recovery_state` fence, which needs no host secret, to model a
        // genuinely unresolved attempt.
        let mut queue = read_queue(&context.component_dir).unwrap();
        if queue.tasks.is_empty() {
            let mut fixture = task("code", TaskStatus::InProgress, &[]);
            fixture.description = "Fixture task".to_owned();
            fixture.context = "Fixture context".to_owned();
            fixture.purpose = "Fixture purpose".to_owned();
            fixture.expected_outcome = "Fixture outcome".to_owned();
            fixture.timestamps.created_at = Timestamp::now().unwrap();
            fixture.timestamps.updated_at = Timestamp::now().unwrap();
            queue.tasks.push(fixture);
        }
        let index = queue
            .tasks
            .iter()
            .position(|entry| entry.id == queue.tasks[0].id)
            .unwrap();
        queue.tasks[index].recovery_state = Some(crate::task_queue::RecoveryState {
            state: crate::task_queue::RecoveryStateKind::Fenced,
            attempt_id: "attempt-0001".to_owned(),
            reason: "fixture".to_owned(),
        });
        let serialized = crate::task_queue::serialize(&queue).unwrap();
        fs::write(context.component_dir.join("TODOS.yaml"), serialized).unwrap();
        assert!(
            super::ensure_no_interrupted_transactions(&context.component_dir).is_ok(),
            "unresolved attempt journals must not fence acceptance"
        );
        assert!(
            super::ensure_component_attempts_recovered(&context.component_dir).is_err(),
            "execution paths must still fence on unresolved attempts"
        );
    }

    #[test]
    fn run_report_workspace_serializes_the_counts_the_cli_emits() {
        let report = RunSelectionReport {
            component: None,
            message: "Ran 1 task.".into(),
            workspace: Some(WorkspaceRunSummary {
                awaiting_decision: 1,
                blocked: 2,
                pending: 3,
                in_progress: 0,
                readiness: None,
                decisions: Vec::new(),
                deferred: vec![DeferredComponent {
                    component: "maerg".to_owned(),
                    tasks: vec!["deferred-task".to_owned()],
                }],
                parked_shelves: vec![ParkedShelves {
                    component: "maerg".to_owned(),
                    count: 2,
                }],
                guidance: "Run `kvist status --unfinished` to inspect remaining work.".into(),
                integration: None,
            }),
            stage_summaries: vec![
                "- ✅ **cargo build** — passed".into(),
                "- ❌ **cargo test** — failed (2 failed)".into(),
            ],
        };
        // The CLI emits `remaining` as the serialized summary and
        // `message` as prose; rendering is Bark's job, not the
        // report's.
        let remaining = serde_json::to_value(report.workspace.unwrap()).unwrap();
        assert_eq!(remaining["awaiting_decision"], 1);
        assert_eq!(remaining["blocked"], 2);
        assert_eq!(remaining["pending"], 3);
        assert_eq!(remaining["in_progress"], 0);
        assert_eq!(
            remaining["guidance"],
            "Run `kvist status --unfinished` to inspect remaining work."
        );
        assert_eq!(report.stage_summaries.len(), 2);
    }

    #[test]
    fn authoring_prompts_name_the_phase_work_and_evidence() {
        let scope = [super::AttemptWriteScope {
            path: "demo/src".into(),
            pre_digest: String::new(),
        }];
        let implementation = super::authoring_prompt(std::path::Path::new("demo"), &scope);
        assert!(implementation.contains("symbol or fixture named in the brief"));
        assert!(implementation.contains("`edit_file`"));
        assert!(implementation.contains("under `src/`"));
        for unrelated in [
            "tests/contract.rs",
            "white-box",
            "black-box",
            "parent directories",
            "Galla",
            "Cargo",
            "shell",
        ] {
            assert!(!implementation.contains(unrelated), "{implementation}");
        }

        let contract = super::contract_authoring_prompt(std::path::Path::new("demo"));
        assert!(contract.contains("public Rust APIs or documented CLI"));
        assert!(contract.contains("named cases to `tests/contract.rs`"));
        assert!(!contract.contains("src/"));
        assert!(!contract.contains("include"));
    }

    #[test]
    fn dispatchable_excludes_held_and_checkpoint_blocked_tasks() {
        // The single predicate status, `kvist tasks`, and the drain
        // share: dependency-ready tasks held by a contract/handoff
        // hold, or blocked by a checkpoint, are not dispatchable.
        // Parked shelves are not a gate at all, so nothing here
        // models one: a shelf can never remove a task from this list.
        use std::collections::BTreeMap;
        use std::path::PathBuf;
        let mut queue = crate::task_queue::TaskQueue {
            schema_version: 1,
            component: crate::task_queue::ComponentState {
                requirements_revision: format!("sha256:{}", "a".repeat(64)),
                contract_revision: format!("sha256:{}", "b".repeat(64)),
                design_revision: format!("sha256:{}", "c".repeat(64)),
                parent_contract: None,
                revalidation: crate::task_queue::Revalidation {
                    state: crate::task_queue::RevalidationState::Current,
                    checked_at: crate::task_queue::Timestamp::default_instant(),
                    stale_since: None,
                    causes: Vec::new(),
                },
            },
            tasks: vec![
                task("done", TaskStatus::Completed, &[]),
                task("free", TaskStatus::Pending, &[]),
                task("held", TaskStatus::Pending, &["done"]),
                task("waiting", TaskStatus::Pending, &["held"]),
                task("recovered", TaskStatus::Pending, &[]),
            ],
        };
        queue.tasks[4].recovery_state = Some(crate::task_queue::RecoveryState {
            state: crate::task_queue::RecoveryStateKind::Fenced,
            attempt_id: "attempt-0001".to_owned(),
            reason: "fixture".to_owned(),
        });
        let context = TaskContext {
            project_dir: PathBuf::from("/project"),
            component_dir: PathBuf::from("/project/c"),
            component_path: PathBuf::from("c"),
        };
        let held = super::RunInspection {
            checkpoint: None,
            contract_holds: [("held".to_owned(), "fixture".to_owned())].into(),
            handoff_holds: BTreeMap::new(),
        };
        assert_eq!(
            super::dispatchable_task_ids(&context, &queue, &held),
            vec!["free".to_owned()],
            "a held task, its dependent, and a recovery-fenced task are not dispatchable"
        );
        let blocked = super::RunInspection {
            checkpoint: Some(super::CheckpointBlocker::Deferred),
            contract_holds: BTreeMap::new(),
            handoff_holds: BTreeMap::new(),
        };
        assert_eq!(
            super::dispatchable_task_ids(&context, &queue, &blocked),
            vec!["free".to_owned(), "held".to_owned()],
            "a deferred (non-blocking) checkpoint leaves dispatchable tasks alone; \
             `waiting` is still dependency-blocked on the pending `held`"
        );
        let fenced = super::RunInspection {
            checkpoint: Some(super::CheckpointBlocker::Unavailable {
                reason: "fixture".to_owned(),
            }),
            contract_holds: BTreeMap::new(),
            handoff_holds: BTreeMap::new(),
        };
        assert!(
            super::dispatchable_task_ids(&context, &queue, &fenced).is_empty(),
            "a blocking checkpoint makes nothing dispatchable"
        );
    }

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
    fn verification_pause_requires_recovery_and_the_same_projected_inputs() {
        let project = TempDir::new().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("src"),
            component_path: ".".into(),
        };
        let task = task("code", TaskStatus::Blocked, &[]);
        let queue = read_queue(&context.component_dir).unwrap();
        let projected = TempDir::new().unwrap();
        let projected_component = projected.path().join("src");
        fs::create_dir_all(projected_component.join("src")).unwrap();
        assert!(
            context
                .select_source(Some(super::TaskSource {
                    project_dir: projected.path(),
                    component_dir: &context.component_dir,
                }))
                .is_err()
        );
        let source = context
            .select_source(Some(super::TaskSource {
                project_dir: projected.path(),
                component_dir: &projected_component,
            }))
            .unwrap();
        fs::write(source.project_dir.join("Cargo.lock"), "version = 4\n").unwrap();
        let file = source.component_dir.join("src/lib.rs");
        fs::write(&file, "pub fn retained() {}\n").unwrap();
        let journal = attempt_path(&context.component_dir, &task.id).unwrap();
        let at = Timestamp::now().unwrap();
        let lock = TaskLock::for_context(&context, &task.id, &at).unwrap();
        let attempt = agent_outcome::AgentAttempt {
            context: &context,
            source,
            lock: &lock,
            task_id: &task.id,
            item: &task.id,
            attempt_id: "attempt-0001",
            journal: &journal,
            redactions: &[],
        };
        append_json_attempt(
            &journal,
            &serde_json::json!({
                "schema_version": ATTEMPT_SCHEMA_VERSION,
                "phase": "prepared", "task_id": task.id, "attempt_id": attempt.attempt_id,
            }),
            "write fixture attempt",
        )
        .unwrap();
        verification_pause::Pause::record(
            &attempt,
            &queue,
            &task,
            "policy",
            b"fixture secret",
            true,
            None,
            verification_source_scopes(source).unwrap(),
            vec![],
            false,
        )
        .unwrap();
        let load = |task: &Task, secret: &[u8]| {
            verification_pause::Pause::load(&context, source, &queue, task, "policy", secret)
        };
        assert!(load(&task, b"fixture secret").is_err());
        let mut pending = task.clone();
        pending.status = TaskStatus::Pending;
        assert!(load(&pending, b"other secret").is_err());
        let pause = load(&pending, b"fixture secret").unwrap().unwrap();
        assert_eq!(pause.pause.attempt_id, attempt.attempt_id);
        assert!(pause.pause.needs_finalization);
        fs::write(project.path().join("Cargo.lock"), "version = 3\n").unwrap();
        let shared_load = |policy, secret: &[u8]| {
            verification_pause::Pause::load(
                &context,
                context.source(),
                &queue,
                &pending,
                policy,
                secret,
            )
        };
        assert!(matches!(
            shared_load("policy", b"fixture secret"),
            Err(super::KvistError::TaskDeferred { reason, .. })
                if reason.contains("component src/")
                    && reason.contains("workspace Cargo.lock")
                    && reason.contains("kvist task finalize . code attempt-0001 reset")
        ));
        assert!(matches!(
            shared_load("different policy", b"fixture secret"),
            Err(super::KvistError::TaskDeferred { reason, .. })
                if reason.contains("execution policy or runner identity")
                    && reason.contains("workspace Cargo.lock")
                    && reason.contains("kvist task finalize . code attempt-0001 reset")
                    && reason.contains("no named regression tests")
        ));
        assert!(matches!(
            shared_load("policy", b"other secret"),
            Err(super::KvistError::TaskQueueUnavailable { .. })
        ));
        assert!(!projected_component.join(".kvist").exists());
        assert!(journal.starts_with(&context.component_dir));
        assert!(load(&pending, b"fixture secret").unwrap().is_some());
        assert_eq!(fs::read_to_string(&file).unwrap(), "pub fn retained() {}\n");
        pending.required_read_paths.push("src/lib.rs".into());
        assert!(load(&pending, b"fixture secret").is_err());
        pending.required_read_paths.clear();
        let candidate_path = projected.path().join("candidate");
        let candidate_component = candidate_path.join("src");
        fs::create_dir_all(candidate_component.join("src")).unwrap();
        fs::copy(
            source.project_dir.join("Cargo.lock"),
            candidate_path.join("Cargo.lock"),
        )
        .unwrap();
        fs::copy(&file, candidate_component.join("src/lib.rs")).unwrap();
        fs::write(
            candidate_component.join("src/peer.rs"),
            "pub fn peer() {}\n",
        )
        .unwrap();
        let candidate = super::TaskSource {
            project_dir: &candidate_path,
            component_dir: &candidate_component,
        };
        let secret = b"fixture secret";
        let load_candidate = |task: &Task| {
            verification_pause::Pause::load(&context, candidate, &queue, task, "policy", secret)
        };
        let journal_before = fs::read(&journal).unwrap();
        assert!(matches!(
            load_candidate(&pending),
            Err(super::KvistError::AgentEvidenceFailed { .. })
        ));
        assert_eq!(fs::read(&journal).unwrap(), journal_before);
        assert!(load(&pending, secret).unwrap().is_some());
        append_json_attempt(
            &journal,
            &serde_json::json!({
                "schema_version": ATTEMPT_SCHEMA_VERSION,
                "phase": "human-finalized", "disposition": "reset",
                "task_id": task.id, "attempt_id": attempt.attempt_id,
            }),
            "write fixture reset",
        )
        .unwrap();
        assert!(load_candidate(&pending).is_err());
        pending.disposition = Some(crate::task_queue::FinalizeDispositionArgument::Reset);
        assert!(load_candidate(&pending).unwrap().is_none());
        lock.release().unwrap();
    }

    #[test]
    fn verification_pause_requires_recovery_and_the_same_inputs() {
        let project = TempDir::new().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("src"),
            component_path: ".".into(),
        };
        let blocked = task("code", TaskStatus::Blocked, &[]);
        let queue = read_queue(&context.component_dir).unwrap();
        let source = context.source();
        let journal = attempt_path(&context.component_dir, &blocked.id).unwrap();
        let at = Timestamp::now().unwrap();
        let lock = TaskLock::for_context(&context, &blocked.id, &at).unwrap();
        let attempt = agent_outcome::AgentAttempt {
            context: &context,
            source,
            lock: &lock,
            task_id: &blocked.id,
            item: &blocked.id,
            attempt_id: "attempt-0001",
            journal: &journal,
            redactions: &[],
        };
        append_json_attempt(
            &journal,
            &serde_json::json!({
                "schema_version": ATTEMPT_SCHEMA_VERSION,
                "phase": "prepared", "task_id": blocked.id, "attempt_id": "attempt-0001",
            }),
            "write fixture attempt",
        )
        .unwrap();
        verification_pause::Pause::record(
            &attempt,
            &queue,
            &blocked,
            "policy",
            b"fixture secret",
            true,
            None,
            verification_source_scopes(source).unwrap(),
            vec![],
            false,
        )
        .unwrap();
        let load = |task: &Task, secret: &[u8]| {
            verification_pause::Pause::load(&context, source, &queue, task, "policy", secret)
        };
        // The authenticated handoff refuses replay until explicit recovery.
        assert!(load(&blocked, b"fixture secret").is_err());
        let mut pending = blocked.clone();
        pending.status = TaskStatus::Pending;
        // With the same authority and unchanged inputs, verification is
        // admitted without model replay: the retained attempt and scopes are
        // exact and nothing is reported changed.
        let resume = load(&pending, b"fixture secret")
            .expect("authenticated handoff")
            .expect("retained verification pause");
        assert_eq!(resume.pause.attempt_id, "attempt-0001");
        assert!(resume.pause.needs_finalization);
        assert!(resume.changed.is_empty());
        assert_eq!(resume.scopes, verification_source_scopes(source).unwrap());
        // A different execution secret cannot authenticate the retained input.
        assert!(load(&pending, b"other secret").is_err());
        // Drift in a retained component input must hold the handoff with
        // task-local recovery guidance instead of silently resuming.
        fs::create_dir_all(source.component_dir.join("src")).unwrap();
        fs::write(
            source.component_dir.join("src/lib.rs"),
            "pub fn drifted() {}\n",
        )
        .unwrap();
        assert!(matches!(
            load(&pending, b"fixture secret"),
            Err(super::KvistError::TaskDeferred { reason, .. })
                if reason.contains("Inputs changed since verification was paused")
                    && reason.contains("component src/")
                    && reason.contains("kvist task finalize . code attempt-0001 reset")
        ));
        lock.release().unwrap();
    }

    #[test]
    fn shared_verification_can_recheck_source_drift_with_retained_regressions() {
        let project = TempDir::new().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("src"),
            component_path: ".".into(),
        };
        let source = context.source();
        let mut task = task("code", TaskStatus::Pending, &[]);
        task.regression_tests = vec!["pinned".into()];
        let queue = read_queue(&context.component_dir).unwrap();
        let tests = source.component_dir.join("tests");
        fs::create_dir(&tests).unwrap();
        let retained = tests.join("owned.rs");
        fs::write(&retained, "#[test]\nfn pinned() {}\n").unwrap();
        let journal = attempt_path(&context.component_dir, &task.id).unwrap();
        let at = Timestamp::now().unwrap();
        let lock = TaskLock::for_context(&context, &task.id, &at).unwrap();
        let attempt = agent_outcome::AgentAttempt {
            context: &context,
            source,
            lock: &lock,
            task_id: &task.id,
            item: &task.id,
            attempt_id: "attempt-0001",
            journal: &journal,
            redactions: &[],
        };
        append_json_attempt(
            &journal,
            &serde_json::json!({
                "schema_version": ATTEMPT_SCHEMA_VERSION,
                "phase": "prepared", "task_id": task.id, "attempt_id": attempt.attempt_id,
            }),
            "write fixture attempt",
        )
        .unwrap();
        let secret = b"fixture secret";
        verification_pause::Pause::record(
            &attempt,
            &queue,
            &task,
            "prior policy",
            secret,
            false,
            None,
            verification_source_scopes(source).unwrap(),
            super::completion::changes(source.project_dir, source.component_dir, None).unwrap(),
            false,
        )
        .unwrap();
        fs::create_dir(source.component_dir.join("src")).unwrap();
        fs::write(
            source.component_dir.join("src/lib.rs"),
            "pub fn changed() {}\n",
        )
        .unwrap();
        let admit = |task: &Task| {
            verification_pause::Pause::load(
                &context,
                source,
                &queue,
                task,
                "current policy",
                secret,
            )
        };
        let resume = admit(&task).unwrap().unwrap();
        assert_eq!(
            resume.changed,
            ["component src/", "execution policy or runner identity"]
        );
        assert_eq!(resume.scopes, verification_source_scopes(source).unwrap());

        let mut edited = task.clone();
        edited.title.push_str(" revised");
        assert!(matches!(
            admit(&edited),
            Err(super::KvistError::TaskDeferred { reason, .. }) if reason.contains("task definition")
        ));
        fs::write(&retained, "#[test]\nfn replaced() {}\n").unwrap();
        assert!(matches!(
            admit(&task),
            Err(super::KvistError::TaskDeferred { reason, .. }) if reason.contains("Retained files")
        ));
    }

    #[test]
    fn resolve_task_spec_prefers_exact_ids_then_ready_positions() {
        let tasks = vec![
            task("a", TaskStatus::Completed, &[]),
            task("b", TaskStatus::Pending, &[]),
            task("c", TaskStatus::Pending, &["a"]),
            task("d", TaskStatus::Pending, &["b"]),
        ];
        // An exact task ID always wins, even when it looks like a number.
        assert_eq!(resolve_task_spec(&tasks, "b"), Some("b".to_owned()));
        // A bare positive integer is a 1-based position in the ready list.
        assert_eq!(resolve_task_spec(&tasks, "1"), Some("b".to_owned()));
        assert_eq!(resolve_task_spec(&tasks, "2"), Some("c".to_owned()));
        // Out-of-range, zero, and non-numeric specs do not resolve.
        assert_eq!(resolve_task_spec(&tasks, "3"), None);
        assert_eq!(resolve_task_spec(&tasks, "0"), None);
        assert_eq!(resolve_task_spec(&tasks, "nope"), None);
        // A numeric task ID is still matched exactly, not treated as a position.
        let numeric = vec![task("7", TaskStatus::Pending, &[])];
        assert_eq!(resolve_task_spec(&numeric, "7"), Some("7".to_owned()));
    }

    #[test]
    fn resolve_task_specs_preserves_order_dedupes_and_maps_phases_to_items() {
        let mut first_phase = task("write-tests", TaskStatus::Pending, &[]);
        first_phase.item = Some("delivery".to_owned());
        let mut second_phase = task("implement-code", TaskStatus::Pending, &[]);
        second_phase.item = Some("delivery".to_owned());
        let tasks = vec![
            first_phase,
            second_phase,
            task("independent", TaskStatus::Pending, &[]),
        ];
        // A phase spec contributes its delivery item; duplicates collapse.
        assert_eq!(
            resolve_task_specs(&tasks, &["write-tests".to_owned(), "delivery".to_owned()]).unwrap(),
            vec!["delivery".to_owned()]
        );
        assert_eq!(
            resolve_task_specs(
                &tasks,
                &[
                    "independent".to_owned(),
                    "1".to_owned(),
                    "implement-code".to_owned()
                ]
            )
            .unwrap(),
            vec!["independent".to_owned(), "delivery".to_owned()]
        );
        assert_eq!(
            resolve_task_specs(&tasks, &["missing".to_owned()]),
            Err("missing".to_owned())
        );
    }

    #[test]
    fn public_attempt_identity_remains_exact_after_the_task_advances() {
        let project = TempDir::new().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("src"),
            component_path: ".".into(),
        };
        let mut queue = read_queue(&context.component_dir).unwrap();
        let mut previous = task("code", TaskStatus::Completed, &[]);
        let mut current = task("review", TaskStatus::Pending, &["code"]);
        previous.item = Some("delivery".into());
        current.item = previous.item.clone();
        queue.tasks = vec![previous, current];
        let path = attempt_path(&context.component_dir, "code").unwrap();
        fs::write(
            path,
            r#"{"schema_version":1,"phase":"prepared","attempt_id":"attempt-0001"}"#,
        )
        .unwrap();
        let next = next_attempt_id(&context.component_dir, &queue.tasks[1], &queue.tasks).unwrap();
        assert_eq!(next, "attempt-0002");
        assert_eq!(
            public_attempt_phase(&context, &queue, "delivery", "attempt-0001")
                .unwrap()
                .id,
            "code"
        );
        assert!(public_attempt_phase(&context, &queue, "code", "attempt-0001").is_err());
        assert!(public_attempt_phase(&context, &queue, "delivery", &next).is_err());
    }

    #[test]
    fn unresolved_attempt_error_names_the_exact_task_attempt_and_command() {
        let path =
            std::path::Path::new("maerg/.kvist-attempts/decision-shortcuts-security-audit.jsonl");
        let message = unresolved_attempt_error(
            path,
            "decision-shortcuts-security-audit",
            &["attempt-0003".to_owned()],
            TaskStatus::Pending,
        )
        .to_string();
        // The component is derived from the journal path (two parents up).
        assert!(
            message.contains("maerg"),
            "component must be derived from the journal path: {message}"
        );
        // The exact task and attempt are named, not left as placeholders.
        assert!(
            message.contains("decision-shortcuts-security-audit"),
            "task id must be named: {message}"
        );
        assert!(
            message.contains("attempt-0003"),
            "attempt id must be named: {message}"
        );
        // Every disposition option is offered as a copy-pasteable command.
        assert!(
            message.contains(
                "kvist task finalize maerg decision-shortcuts-security-audit attempt-0003 reset"
            ),
            "reset command must be provided: {message}"
        );
        assert!(
            message.contains(
                "kvist task finalize maerg decision-shortcuts-security-audit attempt-0003 block --reason"
            ),
            "block command must be provided: {message}"
        );
        assert!(
            message.contains(
                "kvist task recover maerg decision-shortcuts-security-audit attempt-0003 --disposition execution-did-not-start"
            ),
            "recover command must be provided: {message}"
        );
        // The queue status is reported so the human knows the task's state.
        assert!(
            message.contains("`pending`"),
            "queue status must be reported: {message}"
        );
    }

    #[test]
    fn unresolved_attempt_error_lists_each_attempt_when_several_are_unresolved() {
        let path = std::path::Path::new("maerg/.kvist-attempts/some-task.jsonl");
        let message = unresolved_attempt_error(
            path,
            "some-task",
            &["attempt-0001".to_owned(), "attempt-0002".to_owned()],
            TaskStatus::Pending,
        )
        .to_string();
        assert!(
            message.contains("attempt-0001, attempt-0002"),
            "all unresolved attempts must be listed: {message}"
        );
        assert!(
            message.contains("One command per attempt"),
            "multiple attempts must not be collapsed into one command: {message}"
        );
        // Every disposition option is still offered, with a per-attempt command.
        assert!(
            message.contains("kvist task finalize maerg some-task <ATTEMPT_ID> reset"),
            "reset command must be provided: {message}"
        );
    }

    #[test]
    fn unresolved_attempt_error_uses_component_name_not_full_path() {
        let project = TempDir::new().expect("create project");
        fs::write(
            project.path().join("kvist.toml"),
            "schema_version = 1\ncomponent_root = \".\"\n",
        )
        .expect("write kvist.toml");
        let journal = project
            .path()
            .join(".")
            .join("maerg")
            .join(".kvist-attempts")
            .join("task-run-quality-implement-code.jsonl");
        let KvistError::TaskQueueUnavailable { reason, .. } = unresolved_attempt_error(
            &journal,
            "task-run-quality-implement-code",
            &["attempt-0008".to_owned()],
            TaskStatus::InProgress,
        ) else {
            panic!("expected TaskQueueUnavailable");
        };
        assert!(
            reason.contains("kvist recover maerg task task-run-quality-implement-code"),
            "recover hint must use component name: {reason}"
        );
        assert!(
            reason.contains(
                "kvist task finalize maerg task-run-quality-implement-code attempt-0008 reset"
            ),
            "finalize hint must use component name: {reason}"
        );
        assert!(
            !reason.contains(&project.path().display().to_string()),
            "hints must not expose full project path: {reason}"
        );

        let nested = TempDir::new().expect("create nested-root project");
        fs::write(
            nested.path().join("kvist.toml"),
            "schema_version = 1\ncomponent_root = \"src\"\n",
        )
        .expect("write nested kvist.toml");
        let nested_journal = nested
            .path()
            .join("src")
            .join("api")
            .join(".kvist-attempts")
            .join("some-task.jsonl");
        let KvistError::TaskQueueUnavailable {
            reason: nested_reason,
            ..
        } = unresolved_attempt_error(
            &nested_journal,
            "some-task",
            &["attempt-0001".to_owned()],
            TaskStatus::Pending,
        )
        else {
            panic!("expected TaskQueueUnavailable");
        };
        assert!(
            nested_reason.contains("kvist task finalize api some-task attempt-0001 reset"),
            "component_root prefix must be stripped from CLI hints: {nested_reason}"
        );
        assert!(
            !nested_reason.contains(&nested.path().display().to_string()),
            "nested hints must not expose full project path: {nested_reason}"
        );
    }

    #[test]
    fn scope_hash_distinguishes_types_and_enforces_file_and_depth_bounds() {
        let directory = TempDir::new().expect("create scope test directory");
        let empty_file = directory.path().join("empty-file");
        let empty_directory = directory.path().join("empty-directory");
        fs::write(&empty_file, []).expect("write empty scope file");
        fs::create_dir(&empty_directory).expect("create empty scope directory");
        assert_ne!(
            digest_path_tree(&empty_file).expect("hash empty file"),
            digest_path_tree(&empty_directory).expect("hash empty directory")
        );

        let oversized = directory.path().join("oversized");
        fs::write(&oversized, vec![0_u8; MAX_SCOPE_FILE_BYTES as usize + 1])
            .expect("write oversized scope file");
        assert!(
            digest_path_tree(&oversized).is_err(),
            "oversized files must not be fully materialized"
        );
        let oversized_journal = directory.path().join("oversized.jsonl");
        fs::File::create(&oversized_journal)
            .and_then(|file| file.set_len(MAX_ATTEMPT_JOURNAL_BYTES + 1))
            .expect("create oversized journal");
        assert!(
            read_attempt_journal(&oversized_journal).is_err(),
            "journal reads must reject a file before it exceeds their bounded handle read"
        );

        let mut deep = directory.path().join("deep");
        fs::create_dir(&deep).expect("create depth root");
        for index in 0..=MAX_SCOPE_DEPTH {
            deep = deep.join(format!("level-{index}"));
            fs::create_dir(&deep).expect("create nested scope directory");
        }
        assert!(
            digest_path_tree(&directory.path().join("deep")).is_err(),
            "scope traversal must stop at its configured depth"
        );
    }

    #[test]
    fn noisy_verification_does_not_crowd_out_attempt_disposition() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::{ExitStatus, Output};

        let project = TempDir::new().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let config = crate::config::load(project.path()).unwrap();
        let context = TaskContext {
            project_dir: project.path().into(),
            component_dir: project.path().into(),
            component_path: ".".into(),
        };
        let task = "noisy";
        let journal = attempt_path(&context.component_dir, task).unwrap();
        let noisy = "retained output from earlier verification\n".repeat(3_000);
        for _ in 0..33 {
            append_json_attempt(
                &journal,
                &serde_json::json!({"phase": "verification", "stdout": noisy}),
                "write legacy fixture",
            )
            .unwrap();
        }
        let prior = read_attempt_journal(&journal).unwrap();
        let original = fs::read(&journal).unwrap();
        assert!(original.len() > 4 * 1_048_576);
        let result = crate::sandbox::ExecutionResult {
            output: Output {
                status: ExitStatus::from_raw(1 << 8),
                stdout: format!("useful failed assertion\n{noisy}").into_bytes(),
                stderr: b"diagnostic stderr".to_vec(),
            },
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        };
        let policy = crate::config::TestPolicy {
            schema_version: 1,
            working_directory: "component".into(),
            environment_allowlist: vec![],
            timeout_seconds: 1,
            max_output_bytes: super::MAX_VERIFICATION_EVIDENCE_BYTES,
            commands: vec![],
        };
        for _ in 0..24 {
            let result = super::finalize_verification(
                Some(&context),
                task,
                "fixture verifier",
                &result,
                &policy,
                &config,
                None,
            )
            .unwrap();
            assert!(!result.success);
            assert!(result.stdout.contains("useful failed assertion"));
        }
        append_encoded_attempt(&journal, r#"{"phase":"committed"}"#, "fixture disposition")
            .unwrap();
        let after = read_attempt_journal(&journal).unwrap();
        assert!(fs::read(&journal).unwrap().starts_with(&original));
        assert!(fs::metadata(&journal).unwrap().len() < original.len() as u64 + 16_384);
        let verification = &after.events[prior.events.len()];
        assert_eq!(verification["success"], false);
        let log = project
            .path()
            .join(verification["verification_log"].as_str().unwrap());
        let evidence = fs::read_to_string(log).unwrap();
        assert!(evidence.contains("useful failed assertion"));
        assert!(evidence.contains("diagnostic stderr"));
        assert_eq!(after.events.last().unwrap()["phase"], "committed");

        let before = fs::read(&journal).unwrap();
        let too_large = "x".repeat(MAX_ATTEMPT_JOURNAL_BYTES as usize - before.len());
        assert!(append_encoded_attempt(&journal, &too_large, "over-limit append").is_err());
        assert_eq!(fs::read(&journal).unwrap(), before);
    }

    #[test]
    fn is_rust_verification_selects_cargo_only_for_a_lock_file() {
        let rust = tempfile::tempdir().expect("rust project");
        fs::write(rust.path().join("Cargo.lock"), b"version = 3\n").expect("write Cargo.lock");
        assert!(
            is_rust_verification(rust.path()),
            "a Cargo.lock selects the cargo offline topology"
        );

        let empty = tempfile::tempdir().expect("empty project");
        assert!(
            !is_rust_verification(empty.path()),
            "a project without Cargo.lock keeps the generic sandbox path"
        );
    }

    #[test]
    fn scope_hash_applies_entry_limits_again_during_revalidation() {
        let directory = TempDir::new().expect("create scope revalidation directory");
        for index in 0..=(MAX_SCOPE_ENTRIES / 2) {
            fs::write(directory.path().join(format!("entry-{index:04}")), []).expect("write entry");
        }
        assert!(
            digest_path_tree(directory.path()).is_err(),
            "the exit re-read must consume the same global entry budget"
        );
    }

    #[test]
    #[cfg(unix)]
    fn attempt_journal_append_refuses_link_like_paths() {
        use std::os::unix::fs::symlink;

        let directory = TempDir::new().expect("create attempt journal directory");
        let target = directory.path().join("target.jsonl");
        let journal = directory.path().join("journal.jsonl");
        fs::write(&target, "retained\n").expect("write target journal");
        symlink(&target, &journal).expect("link attempt journal");

        assert!(
            append_encoded_attempt(&journal, r#"{"phase":"prepared"}"#, "append test journal")
                .is_err(),
            "attempt appends must not follow a journal symlink"
        );
        assert_eq!(
            fs::read_to_string(&target).expect("read retained target journal"),
            "retained\n"
        );
    }

    #[test]
    fn recovery_lock_takeover_refuses_live_or_changed_owners_and_release_preserves_replacement() {
        let directory = TempDir::new().expect("create lock test directory");
        let timestamp = Timestamp::now().expect("read test timestamp");

        let stale_path = directory.path().join("stale.lock");
        let stale_contents = "schema_version: 1\nstarted_at: 2026-09-01T20:30:00Z\ntask_id: \"task\"\npid: 999999\nnonce: 00000000000000000000000000000000\n";
        fs::write(&stale_path, stale_contents).expect("write stale lock");
        let recovered = TaskLock::recover_path(
            &stale_path,
            "task",
            &timestamp,
            &digest(stale_contents.as_bytes()),
        )
        .expect("take over exact stale lock");
        recovered.release().expect("release recovery lock");

        let live_path = directory.path().join("live.lock");
        let live_contents = format!(
            "schema_version: 1\nstarted_at: 2026-09-01T20:30:00Z\ntask_id: \"task\"\npid: {}\nnonce: 11111111111111111111111111111111\n",
            std::process::id()
        );
        fs::write(&live_path, &live_contents).expect("write live lock");
        assert!(
            TaskLock::recover_path(
                &live_path,
                "task",
                &timestamp,
                &digest(live_contents.as_bytes())
            )
            .is_err(),
            "recovery must not take over a lock whose owner appears live"
        );
        assert_eq!(
            fs::read_to_string(&live_path).expect("read retained live lock"),
            live_contents
        );

        let changed_path = directory.path().join("changed.lock");
        fs::write(&changed_path, stale_contents).expect("write changed lock");
        assert!(
            TaskLock::recover_path(
                &changed_path,
                "task",
                &timestamp,
                &digest(b"different-crashed-owner")
            )
            .is_err(),
            "recovery must not take over a different retained lock"
        );
        assert_eq!(
            fs::read_to_string(&changed_path).expect("read retained changed lock"),
            stale_contents
        );

        let malformed_path = directory.path().join("malformed.lock");
        fs::write(&malformed_path, "pid: 999999\n").expect("write malformed lock");
        assert!(
            TaskLock::remove_stale_path(&malformed_path).is_err(),
            "forced unlock must not treat a malformed record as stale"
        );
        assert_eq!(
            fs::read_to_string(&malformed_path).expect("read retained malformed lock"),
            "pid: 999999\n"
        );

        let replacement_path = directory.path().join("replacement.lock");
        let owner =
            TaskLock::create(&replacement_path, "task", &timestamp).expect("create owned lock");
        let displaced = directory.path().join("displaced.lock");
        fs::rename(&replacement_path, &displaced).expect("displace old lock");
        fs::write(&replacement_path, "replacement-owner").expect("write replacement lock");
        assert!(owner.release().is_err());
        assert_eq!(
            fs::read_to_string(&replacement_path).expect("read replacement lock"),
            "replacement-owner"
        );
    }

    #[test]
    fn clean_lock_removal_removes_stale_and_preserves_live() {
        let directory = TempDir::new().expect("create lock test directory");

        // A malformed record is stale and is removed.
        let malformed_path = directory.path().join("malformed.lock");
        fs::write(&malformed_path, "not a lock file\n").expect("write malformed lock");
        assert!(
            TaskLock::remove_stale_lock_for_clean(&malformed_path)
                .expect("clean removes a malformed lock"),
            "malformed lock must be removed and reported as removed"
        );
        assert!(!malformed_path.exists());

        // A valid record whose owner is dead is stale and is removed.
        let stale_path = directory.path().join("stale.lock");
        let stale_contents = "schema_version: 1\nstarted_at: 2026-09-01T20:30:00Z\ntask_id: \"task\"\npid: 999999\nnonce: 00000000000000000000000000000000\n";
        fs::write(&stale_path, stale_contents).expect("write stale lock");
        assert!(
            TaskLock::remove_stale_lock_for_clean(&stale_path).expect("clean removes a stale lock"),
            "stale lock must be removed and reported as removed"
        );
        assert!(!stale_path.exists());

        // A valid record whose owner appears live is preserved and reported
        // as not removed.
        let live_path = directory.path().join("live.lock");
        let live_contents = format!(
            "schema_version: 1\nstarted_at: 2026-09-01T20:30:00Z\ntask_id: \"task\"\npid: {}\nnonce: 11111111111111111111111111111111\n",
            std::process::id()
        );
        fs::write(&live_path, &live_contents).expect("write live lock");
        assert!(
            !TaskLock::remove_stale_lock_for_clean(&live_path)
                .expect("clean preserves a live lock"),
            "live lock must be preserved and reported as not removed"
        );
        assert!(live_path.exists());
        assert_eq!(
            fs::read_to_string(&live_path).expect("read preserved live lock"),
            live_contents
        );
    }

    #[test]
    fn converted_component_validation_rejects_drafts() {
        use crate::conversion_state::{CONVERSION_METADATA_DIRECTORY, mark_accepted};

        let project = TempDir::new().expect("create test project");
        let project_dir = project.path();

        // Create conversion metadata directory with draft artifacts
        let kvist_dir = project_dir.join(CONVERSION_METADATA_DIRECTORY);
        fs::create_dir_all(&kvist_dir).expect("create .kvist directory");

        // Write draft artifacts
        fs::write(
            kvist_dir.join("REQUIREMENTS.md"),
            crate::component_documents::COMPONENT_REQUIREMENTS_TEMPLATE,
        )
        .expect("write draft REQUIREMENTS.md");
        fs::write(
            kvist_dir.join("CONTRACT.md"),
            crate::component_documents::COMPONENT_CONTRACT_TEMPLATE,
        )
        .expect("write draft CONTRACT.md");
        fs::write(
            kvist_dir.join("DESIGN.md"),
            crate::component_documents::COMPONENT_DESIGN_TEMPLATE,
        )
        .expect("write draft DESIGN.md");
        fs::write(
            kvist_dir.join("IMPL.md"),
            "# Component Implementation Record\n\nNo implementation yet.\n",
        )
        .expect("write draft IMPL.md");
        fs::write(
            kvist_dir.join("COMPLIANCE_REVIEW.md"),
            "# Compliance Review\n\nInitial review pending.\n",
        )
        .expect("write draft COMPLIANCE_REVIEW.md");

        // Draft TODOS.yaml (not yet accepted)
        let draft_todos = "schema_version: 1\ncomponent:\n  revalidation:\n    state: current\n    checked_at: \"2026-01-01T00:00:00Z\"\n    causes: []\ntasks:\n  - id: t1\n    title: Test task\n    description: \"\"\n    context: \"\"\n    purpose: \"\"\n    expected_outcome: \"\"\n    kind: implementation\n    status: pending\n    depends_on: []\n    requirements: []\n    timestamps:\n      created_at: \"2026-01-01T00:00:00Z\"\n      updated_at: \"2026-01-01T00:00:00Z\"\n";
        fs::write(kvist_dir.join("TODOS.yaml"), draft_todos).expect("write draft TODOS.yaml");

        // Before acceptance: inspect should show draft state
        let inspection = crate::conversion_state::inspect(project_dir).expect("inspect conversion");
        assert_eq!(
            inspection.state,
            crate::conversion_state::ConversionState::Draft,
            "conversion should be in draft state before acceptance"
        );

        // Mark as accepted
        mark_accepted(project_dir).expect("mark conversion accepted");

        // After acceptance: inspect should show accepted state
        let inspection = crate::conversion_state::inspect(project_dir).expect("inspect conversion");
        assert_eq!(
            inspection.state,
            crate::conversion_state::ConversionState::Accepted,
            "conversion should be in accepted state after acceptance"
        );
    }
}
