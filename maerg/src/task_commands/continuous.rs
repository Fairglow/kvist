//! Dependency-driven execution and durable, unaccepted item checkpoints.

use super::*;
use crate::config::{CommitFrequency, TaskRunConfig};
use checkpoint::{PreparedCommit, Snapshot};

mod evidence;
pub(super) mod recovery;

const LEDGER_VERSION: u32 = 1;
const MAX_LEDGER_BYTES: u64 = 384 * 1024 * 1024;
const LEDGER_PATH: &str = ".kvist/continuous.json";
pub(in crate::task_commands) const REVIEW_PATH: &str = ".kvist/continuous-reviews";
const SUFFIXES: [&str; 5] = [
    "contract-tests",
    "write-tests",
    "implement-code",
    "security-audit",
    "compliance-review",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum Phase {
    Running,
    Paused,
    AwaitingApproval,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Ledger {
    version: u32,
    component: PathBuf,
    policy: TaskRunConfig,
    policy_identity: String,
    definition_digest: String,
    phase: Phase,
    active_item: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    defer_checkpoints: bool,
    // Keep-work ledgers written before Git anchoring have no expected HEAD.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    manual_recovery: bool,
    completed_items: BTreeSet<String>,
    baseline: Snapshot,
    expected_head: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_branch: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    checkpoint_recovery: Option<String>,
    expected_effects: String,
    pending: Option<PreparedCommit>,
    authentication_tag: String,
}

impl Ledger {
    fn starts_new_run(&self, definition: &str, queue: &TaskQueue) -> bool {
        self.phase == Phase::AwaitingApproval
            && self.pending.is_none()
            && self.definition_digest != definition
            && queue
                .tasks
                .iter()
                .any(|task| task.status != TaskStatus::Completed)
    }

    fn can_adopt_definition(&self) -> bool {
        self.phase == Phase::Paused && self.pending.is_none() && self.checkpoint_recovery.is_none()
    }

    fn effects_must_match(&self) -> bool {
        self.phase != Phase::Paused
            || self.manual_recovery
            || self.expected_head.is_some()
            || self.pending.is_some()
    }

    fn needs_keep_work_refresh(&self) -> bool {
        self.manual_recovery
            && self.policy.commit != CommitFrequency::Manual
            && self.expected_head.is_none()
    }

    fn reconciles_baseline(&self, frequency: CommitFrequency) -> bool {
        self.pending.is_none()
            && frequency != CommitFrequency::Manual
            && self.phase != Phase::AwaitingApproval
    }
}

fn keep_work_refresh_reason(context: &TaskContext) -> String {
    format!(
        "This keep-work ledger predates Git-anchored recovery. Preview `{}` again to bind the retained files to a Git baseline.",
        recovery::keep_work_command(&context.component_path),
    )
}

fn tasks_completed(queue: &TaskQueue) -> bool {
    !queue.tasks.is_empty()
        && queue
            .tasks
            .iter()
            .all(|task| task.status == TaskStatus::Completed)
}

pub(super) fn needs_finalization(context: &TaskContext, queue: &TaskQueue) -> Result<bool> {
    if !tasks_completed(queue) {
        return Ok(false);
    }
    let path = context.component_dir.join(LEDGER_PATH);
    match fs::symlink_metadata(&path) {
        Ok(_) => Ok(load(context, &load_existing_recovery_secret()?)?
            .is_some_and(|ledger| ledger.phase != Phase::AwaitingApproval)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(source) => Err(KvistError::Io {
            operation: "inspect retained component finalization",
            path,
            source,
        }),
    }
}

pub(super) fn inspect_checkpoint(
    context: &TaskContext,
    queue: &TaskQueue,
    policy: &TaskRunConfig,
    dispatch: bool,
) -> Result<Option<CheckpointBlocker>> {
    let path = context.component_dir.join(".kvist");
    let ledger = match fs::symlink_metadata(&path) {
        Ok(metadata) if metadata.is_dir() && !is_link_like(&metadata) => {
            let ledger_path = context.component_dir.join(LEDGER_PATH);
            match fs::symlink_metadata(&ledger_path) {
                Ok(_) => read_ledger(context, &load_existing_recovery_secret()?)?,
                Err(error) if error.kind() == io::ErrorKind::NotFound => None,
                Err(source) => {
                    return Err(KvistError::Io {
                        operation: "inspect continuous ledger",
                        path: ledger_path,
                        source,
                    });
                }
            }
        }
        Ok(_) => {
            return Err(journal_error(
                &path,
                "continuous evidence directory must be a real, non-link directory",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect continuous evidence directory",
                path,
                source,
            });
        }
    };
    if let Some(mut ledger) = ledger {
        let definition = definition_digest(queue)?;
        if !ledger.starts_new_run(&definition, queue) {
            if policy.uses_detached() {
                return Ok(Some(CheckpointBlocker::RetainedRecovery {
                    reason: "Finish the retained shared-checkout run under its original policy before changing execution modes.".into(),
                }));
            }
            if &ledger.policy != policy || ledger.component != context.component_path {
                return Err(error(
                    context,
                    "retained continuous run has a different component or commit policy; inspect retained work under its original policy",
                ));
            }
            if ledger.needs_keep_work_refresh() {
                return Ok(Some(CheckpointBlocker::RetainedRecovery {
                    reason: keep_work_refresh_reason(context),
                }));
            }
            let finalize = ledger.phase != Phase::AwaitingApproval && tasks_completed(queue);

            if (dispatch || finalize)
                && (ledger.definition_digest == definition || ledger.can_adopt_definition())
                && ledger.pending.is_none()
                && ledger.checkpoint_recovery.is_none()
            {
                if policy.commit == CommitFrequency::Item {
                    item_groups(&queue.tasks)?;
                }
                if ledger.effects_must_match() && ledger.expected_effects != effect_digest(context)?
                {
                    return Ok(Some(CheckpointBlocker::RetainedRecovery {
                        reason: EFFECTS_CHANGED.into(),
                    }));
                }
                if ledger.reconciles_baseline(policy.commit) {
                    let after = checkpoint::capture(context)?;
                    match reconcile_checkpoint(context, &mut ledger, &after) {
                        Ok(()) => {}
                        Err(KvistError::DirtyCheckpointScope { reason }) => {
                            return Ok(Some(CheckpointBlocker::RetainedRecovery { reason }));
                        }
                        Err(error) => return Err(error),
                    }
                }
            }
            return Ok(
                if ledger.definition_digest != definition && !ledger.can_adopt_definition() {
                    Some(CheckpointBlocker::DefinitionMismatch {
                        ledger: context
                            .component_dir
                            .join(LEDGER_PATH)
                            .display()
                            .to_string(),
                        active_item: ledger.active_item,
                    })
                } else {
                    ledger
                        .pending
                        .map(|prepared| CheckpointBlocker::PendingCheckpoint {
                            commit: prepared.commit_id,
                        })
                        .or_else(|| {
                            ledger.checkpoint_recovery
                                .or_else(|| (ledger.phase != Phase::AwaitingApproval && tasks_completed(queue))
                                    .then(|| "All tasks completed, but the retained run still needs finalization.".to_owned()))
                                .map(|reason| CheckpointBlocker::RetainedRecovery { reason })
                        })
                        .or_else(|| {
                            (ledger.phase != Phase::AwaitingApproval
                                && policy.commit != CommitFrequency::Manual
                                && ledger.defer_checkpoints)
                                .then_some(CheckpointBlocker::Deferred)
                        })
                },
            );
        }
    }
    if !dispatch || policy.uses_detached() || policy.commit == CommitFrequency::Manual {
        return Ok(None);
    }
    if policy.commit == CommitFrequency::Item {
        item_groups(&queue.tasks)?;
    }
    let paths = checkpoint::inspect_changes(context)?;
    Ok((!paths.is_empty()).then_some(CheckpointBlocker::DirtyBaseline { paths }))
}

pub(super) fn run(
    project_dir: &Path,
    component_path: &Path,
    item: Option<&str>,
    stream: bool,
    allow_control: bool,
    deferred: &mut DeferredTasks,
) -> Result<String> {
    run_with_selection(
        project_dir,
        component_path,
        item,
        None,
        stream,
        allow_control,
        deferred,
        false,
    )
}

/// Runs a component pass restricted to `items` (resolved public task IDs),
/// or to `item` when `items` is `None`, stopping after one executed task
/// when `stop_after_one` is set.
#[allow(clippy::too_many_arguments)]
pub(super) fn run_with_selection(
    project_dir: &Path,
    component_path: &Path,
    item: Option<&str>,
    items: Option<&std::collections::BTreeSet<String>>,
    stream: bool,
    allow_control: bool,
    deferred: &mut DeferredTasks,
    stop_after_one: bool,
) -> Result<String> {
    run_inner_with_selection(
        project_dir,
        component_path,
        item,
        items,
        stream,
        allow_control,
        deferred,
        stop_after_one,
    )
    .map_err(|error| {
        if matches!(error, KvistError::TaskRunCancelled { .. }) {
            return error;
        }
        if matches!(error, KvistError::TaskCheckoutDirty { .. }) {
            error
        } else {
            attention::failure(project_dir, component_path, None, error, None, None)
        }
    })
}

/// The last agent explanation recorded for a component's most
/// recent attempt, if any. Attention briefs prefer this over
/// "no usable agent explanation": the task-level brief written
/// by `run_task_under_lock` already carries it, and the
/// component-level `run.md` should not pretend it does not
/// exist. The explanation is the `stdout` of the latest
/// `agent-execution` record in the most recently modified
/// attempt journal; the caller bounds it.
fn last_agent_explanation(component_dir: &Path) -> Option<String> {
    let attempts = component_dir.join(".kvist-attempts");
    let mut latest: Option<(std::time::SystemTime, String)> = None;
    for entry in fs::read_dir(&attempts).ok()?.flatten() {
        let path = entry.path();
        if !path.extension().is_some_and(|ext| ext == "jsonl") {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        if latest.as_ref().is_some_and(|(when, _)| modified <= *when) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else {
            continue;
        };
        let explanation = text.lines().rev().find_map(|line| {
            let value: serde_json::Value = serde_json::from_str(line).ok()?;
            (value.get("phase")?.as_str()? == "agent-execution")
                .then(|| value.get("stdout")?.as_str())
                .flatten()
                .filter(|text| !text.trim().is_empty())
                .map(str::to_owned)
        });
        if let Some(explanation) = explanation {
            latest = Some((modified, explanation));
        }
    }
    latest.map(|(_, explanation)| explanation)
}

#[allow(clippy::too_many_arguments)]
fn run_inner_with_selection(
    project_dir: &Path,
    component_path: &Path,
    item: Option<&str>,
    items: Option<&std::collections::BTreeSet<String>>,
    stream: bool,
    allow_control: bool,
    deferred: &mut DeferredTasks,
    stop_after_one: bool,
) -> Result<String> {
    sav::install_handler();
    let context = validate_continuous_context(project_dir, component_path)?;
    let config = crate::config::load(project_dir)?;
    super::pre_run_reconciliation(project_dir)?;
    task_verification_policy(&config)?;
    check_policy_approved(project_dir, &config)?;
    let (approval, secret) = load_authenticated_execution_approval(project_dir, &config)?;
    let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let lock = TaskLock::for_context(&context, "continuous-run", &at)?;
    let pass = Pass {
        item,
        items,
        stream,
        allow_control,
        deferred,
        stop_after_one,
    };
    let result = run_locked(&context, &config, &approval, &secret, &lock, pass);
    let result = match (result, lock.release()) {
        (result, Ok(())) => result,
        (Err(original), Err(error)) if is_component_fence(&original) => Err(error),
        (Ok(_), Err(error)) | (Err(error), _) => Err(error),
    };
    // Pauses produced under the pass lock are prepared only now,
    // after the lock drops: capture refuses under a lock. The
    // sweep is best-effort; a failure leaves pauses intact.
    if let Ok(notes) = decisions::auto_prepare(project_dir, component_path)
        && !notes.is_empty()
    {
        for note in notes {
            blad::diagnostic!("{note}");
        }
    }
    // Blocked tasks triage in batches, after the lock drops:
    // shared failure signatures are assessed once per cluster,
    // self-describing failures fail fast. Best-effort; a
    // failure leaves blocked tasks untouched. Triage may move a
    // judgment-shaped cluster to awaiting-decision, so options
    // are prepared again afterwards for anything it moved.
    if let Ok(notes) = triage::auto_triage(project_dir, component_path)
        && !notes.is_empty()
    {
        for note in notes {
            blad::diagnostic!("{note}");
        }
        if let Ok(notes) = decisions::auto_prepare(project_dir, component_path)
            && !notes.is_empty()
        {
            for note in notes {
                blad::diagnostic!("{note}");
            }
        }
    }
    result
}

pub(super) fn run_workspace_component(
    context: &TaskContext,
    stream: bool,
    allow_control: bool,
    deferred: &mut DeferredTasks,
) -> Result<String> {
    run_workspace_component_with_stop(context, stream, allow_control, deferred, false)
}

pub(super) fn run_workspace_component_with_stop(
    context: &TaskContext,
    stream: bool,
    allow_control: bool,
    deferred: &mut DeferredTasks,
    stop_after_one: bool,
) -> Result<String> {
    run_inner_with_selection(
        &context.project_dir,
        &context.component_path,
        None,
        None,
        stream,
        allow_control,
        deferred,
        stop_after_one,
    )
    .map_err(|error| {
        if is_component_fence(&error)
            || matches!(
                error,
                KvistError::TaskRunCancelled { .. } | KvistError::TaskCheckoutDirty { .. }
            )
        {
            return error;
        }
        let explanation = last_agent_explanation(&context.component_dir);
        attention::failure(
            &context.project_dir,
            &context.component_path,
            None,
            error,
            explanation.as_deref(),
            None,
        )
    })
}

pub(super) fn is_component_fence(error: &KvistError) -> bool {
    matches!(
        error,
        KvistError::ContinuousDefinitionMismatch { .. }
            | KvistError::ContinuousComponentFenced { .. }
            | KvistError::AuthoringCargoContextUnavailable { .. }
            | KvistError::TaskComponentNotCurrent { .. }
            | KvistError::TaskVcsNotCurrent { .. }
            | KvistError::TaskLockExists { .. }
    )
}

pub(super) fn component_fence(source: KvistError) -> KvistError {
    KvistError::ContinuousComponentFenced {
        source: Box::new(source),
    }
}

#[derive(Default)]
pub(super) struct DeferredTasks {
    ordinary: BTreeSet<String>,
    refinement: BTreeSet<String>,
}

impl DeferredTasks {
    /// Every task ID deferred in this pass, in sorted order, so the
    /// terminal report can name what it deferred instead of
    /// claiming nothing is ready.
    pub(super) fn ids(&self) -> Vec<String> {
        self.ordinary
            .iter()
            .chain(&self.refinement)
            .cloned()
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect()
    }

    pub(super) fn contains(&self, id: &str) -> bool {
        self.ordinary.contains(id) || self.refinement.contains(id)
    }

    pub(super) fn is_empty(&self) -> bool {
        self.ordinary.is_empty() && self.refinement.is_empty()
    }

    pub(super) fn insert(&mut self, id: String) {
        self.ordinary.insert(id);
    }

    pub(super) fn extend(&mut self, ids: impl IntoIterator<Item = String>) {
        self.ordinary.extend(ids);
    }

    pub(super) fn after_outcome(&mut self, id: String, error: &KvistError) -> bool {
        match error {
            KvistError::TaskAttemptDeferred {
                refinement: Some(RefinementReferral::New),
                ..
            } => return true,
            KvistError::TaskAttemptDeferred {
                refinement: Some(RefinementReferral::Repeated),
                ..
            }
            | KvistError::TaskRefinementDeferred { .. } => {
                self.refinement.insert(id);
            }
            _ => self.insert(id),
        }
        false
    }

    pub(super) fn baseline_moved(&mut self) {
        self.ordinary.clear();
    }
}

pub(in crate::task_commands) struct Pass<'a> {
    /// Single-task fast path: only this public task ID is admitted. When
    /// `items` is set it takes precedence and `item` is `None`.
    pub item: Option<&'a str>,
    /// Multi-task selection: only these public task IDs (resolved from the
    /// caller's specs) are admitted, in queue order. `None` admits every
    /// ready task (continuous mode).
    pub items: Option<&'a std::collections::BTreeSet<String>>,
    pub stream: bool,
    pub allow_control: bool,
    pub deferred: &'a mut DeferredTasks,
    /// Stop after the first task actually executed in this pass, instead of
    /// continuing with independent ready work.
    pub stop_after_one: bool,
}

impl<'a> Pass<'a> {
    pub fn admits(&self, task: &Task) -> bool {
        self.admits_id(task.public_id())
    }

    /// Admits a public task ID (a phase or delivery-task name) under this
    /// pass's selection.
    pub fn admits_id(&self, public_id: &str) -> bool {
        if let Some(items) = self.items {
            return items.contains(public_id);
        }
        self.item.is_none_or(|id| public_id == id)
    }

    /// Whether this pass is restricted to a named selection (one or more
    /// tasks) rather than all ready work.
    pub fn is_selective(&self) -> bool {
        self.items.is_some() || self.item.is_some()
    }
}

fn run_locked(
    context: &TaskContext,
    config: &crate::config::ProjectConfig,
    approval: &ExecutionApproval,
    secret: &[u8],
    lock: &TaskLock,
    Pass {
        item,
        items,
        stream,
        allow_control,
        deferred,
        stop_after_one,
    }: Pass<'_>,
) -> Result<String> {
    let queue = read_queue(&context.component_dir).map_err(component_fence)?;
    let mut baseline_cache = crate::sandbox::RustBaselineCache::default();
    let is_selective = items.is_some() || item.is_some();
    let admits = |task: &Task| match items {
        Some(set) => set.contains(task.public_id()),
        None => item.is_none_or(|id| task.public_id() == id),
    };
    // Public ID of the first task actually executed in this pass, used to
    // stop after its remaining phases finish.
    let mut first_executed: Option<String> = None;
    if let Some(id) = item
        && crate::task_queue::current_phase(&queue.tasks, id).is_none()
    {
        return Err(KvistError::TaskNotFound {
            component: context.component_path.clone(),
            task_id: id.to_owned(),
        });
    }
    if let Some(items) = items {
        for id in items {
            if crate::task_queue::current_phase(&queue.tasks, id).is_none() {
                return Err(KvistError::TaskNotFound {
                    component: context.component_path.clone(),
                    task_id: id.clone(),
                });
            }
        }
    }
    let definition = definition_digest(&queue)?;
    let retained = load(context, secret)
        .map_err(|failure| retained_run_error(context, &failure.to_string()))?;
    let retained = retained.filter(|ledger| !ledger.starts_new_run(&definition, &queue));
    if config.task_run.uses_detached() {
        if retained.is_some() {
            return Err(component_fence(retained_run_error(
                context,
                "finish the retained shared-checkout run under its original policy before changing execution modes",
            )));
        }
        return checkpoint::shelves::schedule::run(
            context,
            approval,
            secret,
            lock,
            Pass {
                item,
                items,
                stream,
                allow_control,
                deferred,
                stop_after_one,
            },
        )
        .map_err(|error| {
            if matches!(
                error,
                KvistError::TaskRunCancelled { .. }
                    | KvistError::TaskRunFailed { .. }
                    | KvistError::TaskCheckoutDirty { .. }
            ) {
                error
            } else {
                component_fence(error)
            }
        });
    }
    checkpoint::shelves::maintain_for_shared(
        context,
        &approval.approval_digest,
        secret,
        lock,
        false,
    )
    .map_err(component_fence)?;
    let queue = read_queue(&context.component_dir).map_err(component_fence)?;
    guard_known_attempt_journals(&context.component_dir, &queue).map_err(component_fence)?;
    ensure_component_attempts_recovered_except(&context.component_dir, &queue, None)
        .map_err(component_fence)?;
    let groups =
        checkpoint_groups(&queue.tasks, config.task_run.commit).map_err(component_fence)?;
    let mut ledger = match retained {
        Some(mut ledger) => {
            if ledger.component != context.component_path || ledger.policy != config.task_run {
                return Err(retained_run_error(
                    context,
                    "retained continuous run has a different component or commit policy; finish or explicitly review its retained checkpoint before changing policy",
                ));
            }
            if ledger.needs_keep_work_refresh() {
                return Err(component_fence(error(
                    context,
                    &keep_work_refresh_reason(context),
                )));
            }
            if ledger.definition_digest != definition {
                if !ledger.can_adopt_definition() {
                    return Err(KvistError::ContinuousDefinitionMismatch {
                        component: context.component_path.clone(),
                        ledger: context.component_dir.join(LEDGER_PATH),
                        recovery: recovery::command(&context.component_path),
                    });
                }
                ledger.definition_digest = definition;
                if ledger.active_item.take().is_some() {
                    // A revised grouping cannot safely own the old group's effects.
                    ledger.defer_checkpoints = true;
                }
                ledger.completed_items.retain(|item| {
                    groups
                        .as_ref()
                        .and_then(|groups| groups.get(item))
                        .is_some_and(|ids| {
                            ids.iter().all(|id| {
                                task_by_id(&queue.tasks, id)
                                    .is_some_and(|task| task.status == TaskStatus::Completed)
                            })
                        })
                });
            }
            if ledger.policy_identity != approval.approval_digest {
                if ledger.pending.is_some() {
                    return Err(retained_run_error(
                        context,
                        "execution policy changed with a pending checkpoint; review and finish the retained checkpoint under its original policy",
                    ));
                }
                ledger.policy_identity = approval.approval_digest.clone();
            }
            if ledger.effects_must_match() && ledger.expected_effects != effect_digest(context)? {
                if tasks_completed(&queue)
                    && ledger.phase != Phase::AwaitingApproval
                    && ledger.pending.is_none()
                {
                    return Err(record_checkpoint_recovery(
                        context,
                        &mut ledger,
                        secret,
                        lock,
                        "All tasks and attempts are reconciled, but current files differ from recorded run effects. Finalization cannot safely checkpoint these files.",
                    )?);
                }
                return Err(retained_run_error(context, EFFECTS_CHANGED));
            }
            if ledger.reconciles_baseline(config.task_run.commit) {
                let after = checkpoint::capture(context)?;
                let reconciled = reconcile_checkpoint(context, &mut ledger, &after);
                persist_checkpoint_conflict(context, &mut ledger, secret, lock, reconciled)?;
            }
            ledger
        }
        None => {
            let baseline = checkpoint::capture(context)?;
            let (head, branch) = if config.task_run.commit == CommitFrequency::Manual {
                (None, None)
            } else {
                let anchor = checkpoint::head_branch(context)?;
                let head = checkpoint::ensure_clean(context, &baseline).map_err(|error| {
                    if matches!(error, KvistError::DirtyCheckpointScope { .. }) {
                        component_fence(dirty_baseline_error(context, error))
                    } else {
                        error
                    }
                })?;
                if head != anchor.0 || checkpoint::head_branch(context)? != anchor {
                    return Err(error(
                        context,
                        "HEAD or branch changed during run admission",
                    ));
                }
                (Some(head), Some(anchor.1))
            };
            Ledger {
                version: LEDGER_VERSION,
                component: context.component_path.clone(),
                policy: config.task_run.clone(),
                policy_identity: approval.approval_digest.clone(),
                definition_digest: definition,
                phase: Phase::Running,
                active_item: None,
                defer_checkpoints: false,
                manual_recovery: false,
                completed_items: groups
                    .as_ref()
                    .map(|groups| {
                        groups
                            .iter()
                            .filter(|(_, ids)| {
                                ids.iter().all(|id| {
                                    task_by_id(&queue.tasks, id)
                                        .is_some_and(|task| task.status == TaskStatus::Completed)
                                })
                            })
                            .map(|(item, _)| item.clone())
                            .collect()
                    })
                    .unwrap_or_default(),
                baseline,
                expected_head: head,
                expected_branch: branch,
                checkpoint_recovery: None,
                expected_effects: effect_digest(context)?,
                pending: None,
                authentication_tag: String::new(),
            }
        }
    };
    save(context, &mut ledger, secret)?;
    if sav::take_interrupted() {
        ledger.phase = Phase::Paused;
        save(context, &mut ledger, secret)?;
        return Err(error(
            context,
            "continuous run interrupted before checkpoint recovery; retained work was not replayed",
        ));
    }
    if ledger.pending.is_some() {
        finish_checkpoint(context, &mut ledger, secret, lock)
            .map_err(|failure| retained_run_error(context, &failure.to_string()))?;
    }
    let mut reported_holds = BTreeSet::new();
    // Tasks whose hard failure already ended this component's pass
    // once. A second hard failure on a *different* task in the same
    // pass is recorded and skipped rather than aborting the pass:
    // one blocked task must not starve the component's other
    // independent ready work. The first hard failure is still
    // surfaced as the pass's error at the end of the loop.
    let mut hard_failed: BTreeSet<String> = BTreeSet::new();
    let mut first_hard_failure: Option<KvistError> = None;
    // Every task outcome this pass, in execution order, rendered as
    // one digest at the terminal return below. Without it, a long
    // overnight pass leaves the operator mining transcripts for
    // what completed, what blocked and why, and what deferred.
    let mut digest = PassDigest::default();
    loop {
        lock.revalidate()?;
        if sav::take_interrupted() {
            ledger.phase = Phase::Paused;
            save(context, &mut ledger, secret)?;
            return Err(error(
                context,
                "continuous run interrupted at a safe boundary; completed tasks were retained; rerun the same command after inspection",
            ));
        }
        let queue = read_queue(&context.component_dir)?;
        if definition_digest(&queue)? != ledger.definition_digest {
            return Err(error(
                context,
                "task definitions changed while the run was active; no later task was started",
            ));
        }
        if let Some(item) = ledger.active_item.as_ref()
            && let Some(groups) = groups.as_ref()
        {
            let ids = groups
                .get(item)
                .ok_or_else(|| error(context, "active item was removed from the queue"))?;
            if ids.iter().all(|id| {
                task_by_id(&queue.tasks, id)
                    .is_some_and(|task| task.status == TaskStatus::Completed)
            }) {
                if queue
                    .tasks
                    .iter()
                    .all(|task| task.status == TaskStatus::Completed)
                {
                    record_final_state(context, &queue, config)?;
                    ledger.expected_effects = effect_digest(context)?;
                    save(context, &mut ledger, secret)?;
                }
                checkpoint_item(context, &mut ledger, secret, lock)?;
                continue;
            }
        }
        if queue
            .tasks
            .iter()
            .all(|task| task.status == TaskStatus::Completed)
        {
            if ledger.phase != Phase::AwaitingApproval {
                record_final_state(context, &queue, config)?;
                if config.task_run.commit == CommitFrequency::Component || ledger.defer_checkpoints
                {
                    ledger.expected_effects = effect_digest(context)?;
                    save(context, &mut ledger, secret)?;
                    create_checkpoint(context, &mut ledger, secret, lock, "component")?;
                }
                ledger.phase = Phase::AwaitingApproval;
                ledger.expected_effects = effect_digest(context)?;
                save(context, &mut ledger, secret)?;
            }
            if let Some(id) = item {
                return Ok(format!(
                    "Task `{id}` completed. Component `{}` is awaiting human approval; no work was accepted automatically.",
                    context.component_path.display(),
                ));
            }
            return Ok(format!(
                "Component `{}` execution is complete and awaiting human approval; no work was accepted automatically.\nTasks awaiting decisions: 0.\nReview IMPL.md, the Markdown review index at {}, and the resulting changes. `component accept` accepts intent only, not implementation.\nRun ledger: {}",
                context.component_path.display(),
                context
                    .component_dir
                    .join(REVIEW_PATH)
                    .join("component.md")
                    .display(),
                context.component_dir.join(LEDGER_PATH).display(),
            ));
        }
        let current = crate::task_queue::current_phases(&queue.tasks);
        if let Some(id) = item
            && current
                .iter()
                .any(|task| task.public_id() == id && task.status == TaskStatus::Completed)
        {
            ledger.phase = Phase::Paused;
            save(context, &mut ledger, secret)?;
            return Ok(format!(
                "Task `{id}` completed; no work was accepted automatically."
            ));
        }
        let mut holds = BTreeMap::new();
        let ready = current
            .iter()
            .copied()
            .filter(|task| {
                admits(task)
                    && task_is_ready_in_project(context, task, &queue)
                    && !deferred.contains(&task.id)
            })
            .filter(|task| {
                let Some(reason) = contract_gate::shared_hold(context, task, &queue) else {
                    return true;
                };
                if reported_holds.insert(task.id.clone()) {
                    blad::diagnostic!(
                        "Contract task `{}` held before dispatch: {reason}",
                        task.public_id()
                    );
                }
                holds.insert(task.id.clone(), format!("{}: {reason}", task.public_id()));
                false
            })
            .collect::<Vec<_>>();
        let selected = ready.iter().copied().find(|task| {
            ledger.active_item.as_ref().is_none_or(|item| {
                groups.as_ref().is_some_and(|groups| {
                    groups.get(item).is_some_and(|ids| ids.contains(&task.id))
                })
            })
        });
        let Some(task) = selected else {
            if ledger.active_item.is_some() && !ready.is_empty() {
                // The original baseline must not be published under a different item's name.
                ledger.defer_checkpoints = true;
                ledger.active_item = None;
                save(context, &mut ledger, secret)?;
                blad::diagnostic!(
                    "Deferring automatic checkpoints for `{}` until component completion; continuing independent work.",
                    context.component_path.display()
                );
                continue;
            }
            ledger.phase = Phase::Paused;
            save(context, &mut ledger, secret)?;
            let held_summary = if holds.is_empty() {
                String::new()
            } else {
                format!(
                    "\nContract tests held before dispatch:\n{}",
                    holds.values().cloned().collect::<Vec<_>>().join("\n")
                )
            };
            let waiting = current
                .clone()
                .into_iter()
                .filter(|task| admits(task) && task.status != TaskStatus::Completed)
                .map(|task| {
                    let separator = if task.item.is_some() { " — " } else { ": " };
                    format!(
                        "{}{separator}{}{}",
                        task.public_id(),
                        crate::task_queue::visible_status(task, status_name(task.status)),
                        task.blocked_reason
                            .as_ref()
                            .map(|reason| format!(" ({reason})"))
                            .unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            if let Some(id) = item {
                let phase = crate::task_queue::current_phase(&queue.tasks, id);
                let component = decisions::component_argument(&context.component_path);
                if phase.is_some_and(|task| task.status == TaskStatus::AwaitingDecision) {
                    return Ok(format!(
                        "{waiting}\nInspect with `kvist decision {component} show {id}`."
                    ));
                }
                let prerequisites = phase
                    .into_iter()
                    .flat_map(|task| &task.depends_on)
                    .filter_map(|dependency| task_by_id(&queue.tasks, dependency))
                    .filter(|task| task.status != TaskStatus::Completed && task.public_id() != id)
                    .map(Task::public_id)
                    .collect::<BTreeSet<_>>();
                let prerequisites = if prerequisites.is_empty() {
                    String::new()
                } else {
                    format!(
                        "\nWaiting for: {}.",
                        prerequisites.into_iter().collect::<Vec<_>>().join(", ")
                    )
                };
                return Err(error(
                    context,
                    &format!(
                        "{waiting}{prerequisites}{held_summary}\nNo later phase ran. Inspect `kvist status {component}` for blockers or prerequisites."
                    ),
                ));
            }
            let awaiting = crate::task_queue::awaiting_decision_count(&queue.tasks);
            if !holds.is_empty()
                || !deferred.is_empty()
                || awaiting > 0
                || queue
                    .tasks
                    .iter()
                    .any(|task| task.status == TaskStatus::Blocked)
            {
                let component = decisions::component_argument(&context.component_path);
                let guidance = if awaiting > 0 {
                    format!("Use `kvist decision {component}` to review queued decisions.")
                } else if !deferred.is_empty() {
                    format!(
                        "Use `kvist task run {component}` to retry deferred tasks after addressing their diagnostics."
                    )
                } else {
                    format!(
                        "Use `kvist status {component} --unfinished` to inspect remaining tasks."
                    )
                };
                let deferred_summary = if deferred.is_empty() {
                    String::new()
                } else {
                    let ids = queue
                        .tasks
                        .iter()
                        .filter(|task| deferred.contains(&task.id))
                        .map(Task::public_id)
                        .collect::<BTreeSet<_>>();
                    format!(
                        "\nDeferred until a later run (see task logs): {}.",
                        ids.into_iter().collect::<Vec<_>>().join(", ")
                    )
                };
                deferred.extend(holds.into_keys());
                // A hard failure recorded earlier in this pass is
                // surfaced now that no ready work remains, so the
                // pass still reports the failure instead of
                // claiming clean exhaustion. Attach the pass
                // digest so the operator sees every outcome, not
                // only the first failure.
                if let Some(failure) = first_hard_failure {
                    return Err(error(
                        context,
                        &format!(
                            "{failure}{}",
                            digest.render(&context.component_path.display().to_string())
                        ),
                    ));
                }
                return Ok(format!(
                    "Component `{}` has no more ready work for this pass. Tasks awaiting decisions: {awaiting}.{deferred_summary}{held_summary}\nRemaining work:\n{waiting}\n{guidance} Run `kvist task run` for ready work across the project.{}",
                    context.component_path.display(),
                    digest.render(&context.component_path.display().to_string()),
                ));
            }
            if let Some(failure) = first_hard_failure {
                return Err(error(
                    context,
                    &format!(
                        "{failure}{}",
                        digest.render(&context.component_path.display().to_string())
                    ),
                ));
            }
            // A selection whose admitted tasks are all complete is
            // done, even when unselected tasks remain: report success
            // (matching the detached schedule path) instead of
            // claiming the run cannot advance.
            if let Some(items) = items
                && current
                    .iter()
                    .filter(|task| items.contains(task.public_id()))
                    .all(|task| task.status == TaskStatus::Completed)
            {
                return Ok(format!(
                    "Selected tasks in component `{}` are complete; no work was accepted automatically.",
                    context.component_path.display()
                ));
            }
            return Err(error(
                context,
                &format!(
                    "no dependency-ready work can advance the run. Tasks awaiting decisions: 0.\nRemaining work:\n{waiting}\nInspect `kvist status --unfinished` and retained attempt evidence; no task was unblocked automatically.{}",
                    digest.render(&context.component_path.display().to_string()),
                ),
            ));
        };
        if let Some(groups) = groups.as_ref()
            && !ledger.defer_checkpoints
            && ledger.active_item.is_none()
        {
            let item = groups
                .iter()
                .find(|(_, ids)| ids.contains(&task.id))
                .map(|(item, _)| item.clone())
                .ok_or_else(|| error(context, "ready task has no checkpoint group"))?;
            ledger.active_item = Some(item);
        }
        ledger.phase = Phase::Running;
        ledger.expected_effects = effect_digest(context)?;
        save(context, &mut ledger, secret)?;
        run_reporting::task_start(
            task.public_id(),
            task.phase_label(),
            &format!("in `{}`", context.component_path.display()),
        );
        let outcome = run_task_under_lock(
            &context.project_dir,
            &context.component_path,
            (&task.id, task.public_id()),
            (stream, allow_control),
            TaskRunMode::Continuous { projected: None },
            Some(lock),
            RunResources {
                baseline_cache: &mut baseline_cache,
                projected_revisions: None,
            },
        );
        first_executed.get_or_insert_with(|| task.public_id().to_owned());
        ledger.expected_effects = effect_digest(context)?;
        let after = read_queue(&context.component_dir)?;
        let recorded = task_by_id(&after.tasks, &task.id)
            .ok_or_else(|| error(context, "executed task disappeared"))?;
        let status = recorded.status;
        ledger.phase = if outcome.is_ok() && status == TaskStatus::Completed {
            Phase::Running
        } else {
            Phase::Paused
        };
        save(context, &mut ledger, secret)?;
        let reconciled = matches!(
            (&outcome, status),
            (
                Err(KvistError::TaskLocallyBlocked { .. }),
                TaskStatus::Blocked
            ) | (
                Err(KvistError::TaskDeferred { .. }
                    | KvistError::TaskRefinementDeferred { .. }
                    | KvistError::TaskAttemptDeferred { .. }),
                TaskStatus::Pending
            )
        );
        if reconciled
            && let Err(diagnostic) = &outcome
            && !sav::take_interrupted()
        {
            ensure_component_attempts_recovered_except(&context.component_dir, &after, None)?;
            let retry_after_refinement = status == TaskStatus::Pending
                && deferred.after_outcome(task.id.clone(), diagnostic);
            blad::diagnostic!("{diagnostic}");
            let next = if retry_after_refinement {
                "Requesting architect guidance before retrying this phase."
            } else if !is_selective {
                "Continuing with independent ready work."
            } else {
                "No later phase of the selected task will run."
            };
            let outcome = if status == TaskStatus::Pending {
                "pending (deferred)"
            } else {
                "blocked"
            };
            digest.record(
                task.public_id(),
                if status == TaskStatus::Pending {
                    PassOutcome::Deferred
                } else {
                    PassOutcome::Blocked
                },
                recorded.blocked_reason.as_deref(),
            );
            let reason = run_reporting::reason(recorded.blocked_reason.as_deref());
            run_reporting::phase(context, task, outcome, &format!("{next}{reason}"));
            if stop_after_one
                && first_executed.as_deref() == Some(task.public_id())
                && !crate::task_queue::current_phases(&after.tasks)
                    .into_iter()
                    .any(|phase| {
                        phase.public_id() == task.public_id()
                            && phase.status != TaskStatus::Completed
                            && phase.status != TaskStatus::Blocked
                    })
            {
                // The first task's phases have all advanced (or it is
                // blocked); do not start a different task.
                ledger.phase = Phase::Paused;
                save(context, &mut ledger, secret)?;
                return Ok(format!(
                    "Stopped after one task (`{}`) in component `{}`; no further task was started. Rerun `kvist task run` to continue.",
                    task.public_id(),
                    context.component_path.display()
                ));
            }
            continue;
        }
        let output = outcome.inspect_err(|_| {
            let reason = run_reporting::reason(recorded.blocked_reason.as_deref());
            run_reporting::phase(
                context,
                task,
                status_name(status),
                &format!("Run stopped; inspect retained state before retrying.{reason}"),
            );
        })?;
        if task.item.is_some() && status == TaskStatus::Completed {
            run_reporting::phase(context, task, "phase completed", "Not human acceptance.");
        } else {
            blad::diagnostic!("{output}");
        }
        digest.record(
            task.public_id(),
            match status {
                TaskStatus::Completed => PassOutcome::Completed,
                TaskStatus::AwaitingDecision => PassOutcome::AwaitingDecision,
                _ => PassOutcome::HardFailed,
            },
            recorded.blocked_reason.as_deref(),
        );
        match status {
            TaskStatus::Completed => {
                // Stop only once the first task's whole group is done, so a
                // multi-phase delivery task runs to its end first.
                let group_done = match groups.as_ref() {
                    Some(groups) => groups
                        .values()
                        .find(|ids| ids.contains(&task.id))
                        .is_none_or(|ids| {
                            ids.iter().all(|id| {
                                task_by_id(&after.tasks, id)
                                    .is_some_and(|phase| phase.status == TaskStatus::Completed)
                            })
                        }),
                    None => true,
                };
                if stop_after_one && group_done {
                    ledger.phase = Phase::Paused;
                    save(context, &mut ledger, secret)?;
                    return Ok(format!(
                        "Stopped after one task (`{}`) in component `{}`; no further task was started. Rerun `kvist task run` to continue.",
                        first_executed.as_deref().unwrap_or(task.public_id()),
                        context.component_path.display()
                    ));
                }
            }
            TaskStatus::AwaitingDecision => run_reporting::phase(
                context,
                task,
                "awaiting decision",
                if !is_selective {
                    "Waiting for human input. Continuing with independent ready work."
                } else {
                    "Waiting for human input. No later phase of the selected task will run."
                },
            ),
            _ => {
                // A hard failure on an already-failed task, or a
                // second hard failure in this pass, must not abort
                // the remaining independent ready work. Record the
                // first hard failure and keep going; the caller
                // surfaces it once no ready work remains. The
                // failing task itself is durably blocked (or
                // otherwise recorded), so it will not be retried
                // in this pass.
                if hard_failed.insert(task.id.clone()) {
                    if first_hard_failure.is_none() {
                        first_hard_failure = Some(error(
                            context,
                            &format!(
                                "continuous task `{}` stopped in {}; later tasks were not started.\n{output}",
                                task.id,
                                status_name(status),
                            ),
                        ));
                    }
                    blad::diagnostic!(
                        "Task `{}` hard-failed in component `{}`; continuing with independent ready work. The first hard failure will be reported when the pass drains.",
                        task.public_id(),
                        context.component_path.display(),
                    );
                    continue;
                }
                return Err(error(
                    context,
                    &format!(
                        "continuous task `{}` stopped in {}; later tasks were not started.\n{output}",
                        task.id,
                        status_name(status),
                    ),
                ));
            }
        }
    }
}

/// One task's outcome within a continuous pass.
#[derive(Clone, Copy, PartialEq, Eq)]
enum PassOutcome {
    Completed,
    Blocked,
    Deferred,
    AwaitingDecision,
    HardFailed,
}

impl PassOutcome {
    fn label(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Blocked => "blocked",
            Self::Deferred => "deferred",
            Self::AwaitingDecision => "awaiting decision",
            Self::HardFailed => "hard-failed",
        }
    }
}

/// Ordered record of every task outcome in one continuous pass,
/// rendered as a single digest at the terminal return. This is
/// what an operator needs in the morning: what completed, what
/// blocked and why (first reason line only), what deferred and
/// why, and where the retained evidence lives — without mining
/// the transcript for each task.
#[derive(Default)]
struct PassDigest {
    entries: Vec<(String, PassOutcome, Option<String>)>,
}

impl PassDigest {
    fn record(&mut self, public_id: &str, outcome: PassOutcome, reason: Option<&str>) {
        let first_line = reason
            .and_then(|text| text.lines().next())
            .map(str::trim)
            .filter(|line| !line.is_empty())
            .map(|line| line.chars().take(180).collect::<String>());
        self.entries
            .push((public_id.to_owned(), outcome, first_line));
    }

    /// Render the digest, or an empty string when nothing ran
    /// (so terminal messages stay unchanged for empty passes).
    fn render(&self, component: &str) -> String {
        if self.entries.is_empty() {
            return String::new();
        }
        let mut out = format!("\nPass digest for component `{component}`:");
        for (kind, label) in [
            (PassOutcome::Completed, "Completed"),
            (PassOutcome::Blocked, "Blocked"),
            (PassOutcome::Deferred, "Deferred"),
            (PassOutcome::AwaitingDecision, "Awaiting decision"),
            (PassOutcome::HardFailed, "Hard-failed"),
        ] {
            let rows: Vec<String> = self
                .entries
                .iter()
                .filter(|(_, outcome, _)| *outcome == kind)
                .map(|(id, _, reason)| match reason {
                    Some(reason) => format!("- {id}: {reason}"),
                    None => format!("- {id}"),
                })
                .collect();
            if !rows.is_empty() {
                out.push_str(&format!("\n{label} ({}):\n{}", rows.len(), rows.join("\n")));
            }
        }
        out
    }
}

fn dirty_baseline_error(context: &TaskContext, error: KvistError) -> KvistError {
    let status = format!(
        "kvist status {}",
        decisions::component_argument(&context.component_path)
    );
    let reason = match checkpoint::inspect_changes(context) {
        Ok(paths) if !paths.is_empty() => {
            let dirty = checkpoint::baseline::describe_dirty(&paths);
            let hint = crate::status::checkpoint_guidance(
                &CheckpointBlocker::DirtyBaseline { paths },
                &context.component_path,
            );
            format!("dirty overlapping checkpoint paths: {dirty}. {hint}")
        }
        Ok(_) => format!(
            "{error}. The scope changed during admission; refresh `{status}` before retrying."
        ),
        Err(inspection) => {
            format!("{error}. Could not list dirty paths: {inspection}. Inspect `{status}`.")
        }
    };
    KvistError::VcsCommitFailed { reason }
}

fn checkpoint_item(
    context: &TaskContext,
    ledger: &mut Ledger,
    secret: &[u8],
    lock: &TaskLock,
) -> Result<()> {
    let item = ledger
        .active_item
        .clone()
        .ok_or_else(|| error(context, "no active checkpoint item"))?;
    create_checkpoint(context, ledger, secret, lock, &item)?;
    ledger.completed_items.insert(item);
    ledger.active_item = None;
    save(context, ledger, secret)
}

fn create_checkpoint(
    context: &TaskContext,
    ledger: &mut Ledger,
    secret: &[u8],
    lock: &TaskLock,
    item: &str,
) -> Result<()> {
    if effect_digest(context)? != ledger.expected_effects {
        return Err(retained_run_error(
            context,
            "files changed before checkpoint preparation; inspect retained effects",
        ));
    }
    let after = checkpoint::capture(context)?;
    let reconciled = reconcile_checkpoint(context, ledger, &after);
    persist_checkpoint_conflict(context, ledger, secret, lock, reconciled)?;
    if after != ledger.baseline {
        let head = ledger
            .expected_head
            .as_deref()
            .ok_or_else(|| error(context, "automatic checkpoint has no recorded HEAD"))?;
        let message = checkpoint::subject(context.component_path.display(), item);
        blad::diagnostic!(
            "Preparing local unaccepted checkpoint for `{item}`; existing Git signing policy remains in effect."
        );
        let prepared = checkpoint::prepare(context, head, &ledger.baseline, &after, &message);
        let prepared = persist_checkpoint_conflict(context, ledger, secret, lock, prepared)?;
        if ledger.expected_branch.as_ref() != Some(&prepared.branch) {
            let conflict = Err::<(), _>(KvistError::DirtyCheckpointScope {
                reason: "branch changed during checkpoint preparation".into(),
            });
            persist_checkpoint_conflict(context, ledger, secret, lock, conflict)?;
        }
        ledger.pending = Some(prepared);
        save(context, ledger, secret)?;
        finish_checkpoint(context, ledger, secret, lock)?;
    }
    Ok(())
}

fn reconcile_checkpoint(
    context: &TaskContext,
    ledger: &mut Ledger,
    after: &Snapshot,
) -> Result<()> {
    let head = ledger
        .expected_head
        .as_deref()
        .ok_or_else(|| error(context, "automatic checkpoint has no recorded HEAD"))?;
    let anchor = checkpoint::head_branch(context)?;
    if ledger
        .expected_branch
        .as_ref()
        .is_some_and(|branch| *branch != anchor.1)
    {
        return Err(KvistError::DirtyCheckpointScope {
            reason:
                "branch differs from the retained checkpoint; switch back to the recorded branch"
                    .into(),
        });
    }
    let (head, baseline) = checkpoint::reconcile_baseline(context, head, &ledger.baseline, after)?;
    if checkpoint::head_branch(context)? != (head.clone(), anchor.1.clone()) {
        return Err(KvistError::DirtyCheckpointScope {
            reason: "HEAD or branch changed while reconciling the retained checkpoint".into(),
        });
    }
    ledger.expected_head = Some(head);
    ledger.expected_branch = Some(anchor.1);
    ledger.baseline = baseline;
    ledger.checkpoint_recovery = None;
    Ok(())
}

fn persist_checkpoint_conflict<T>(
    context: &TaskContext,
    ledger: &mut Ledger,
    secret: &[u8],
    lock: &TaskLock,
    result: Result<T>,
) -> Result<T> {
    let Err(failure @ KvistError::DirtyCheckpointScope { .. }) = result else {
        return result;
    };
    lock.revalidate()?;
    if ledger.pending.is_some() || effect_digest(context)? != ledger.expected_effects {
        return Err(retained_run_error(context, &failure.to_string()));
    }
    let queue = read_queue(&context.component_dir)?;
    if definition_digest(&queue)? != ledger.definition_digest {
        return Err(retained_run_error(context, &failure.to_string()));
    }
    guard_known_attempt_journals(&context.component_dir, &queue)?;
    ensure_component_attempts_recovered_except(&context.component_dir, &queue, None)?;
    Err(record_checkpoint_recovery(
        context,
        ledger,
        secret,
        lock,
        &failure.to_string(),
    )?)
}

fn record_checkpoint_recovery(
    context: &TaskContext,
    ledger: &mut Ledger,
    secret: &[u8],
    lock: &TaskLock,
    reason: &str,
) -> Result<KvistError> {
    lock.revalidate()?;
    ledger.checkpoint_recovery = Some(reason.to_owned());
    save(context, ledger, secret)?;
    Ok(component_fence(retained_run_error(context, reason)))
}

fn finish_checkpoint(
    context: &TaskContext,
    ledger: &mut Ledger,
    secret: &[u8],
    lock: &TaskLock,
) -> Result<()> {
    lock.revalidate()?;
    let prepared = ledger
        .pending
        .as_ref()
        .ok_or_else(|| error(context, "no prepared checkpoint"))?;
    // A prepared checkpoint whose commit is not an ancestor of HEAD was never
    // published: HEAD advanced past its parent (external commits) while the
    // checkpoint was retained. `finish` would reject because HEAD is neither
    // the expected parent nor the commit. When the worktree still matches the
    // checkpoint's after-snapshot, re-prepare it against the current HEAD so
    // the retained delta is published and the run continues. No task is
    // replayed; only the unaccepted checkpoint is re-based.
    let (head, _branch) = checkpoint::head_branch(context)?;
    if head != prepared.expected_head && head != prepared.commit_id {
        blad::diagnostic!(
            "Retained checkpoint was orphaned by external commits; re-preparing it against the current HEAD."
        );
        let reprepared = checkpoint::reprepare(
            context,
            prepared,
            &checkpoint::subject(
                context.component_path.display(),
                ledger.active_item.as_deref().unwrap_or("component"),
            ),
        )?;
        ledger.pending = Some(reprepared);
        save(context, ledger, secret)?;
    }
    let prepared = ledger
        .pending
        .as_ref()
        .ok_or_else(|| error(context, "no prepared checkpoint"))?;
    let commit = checkpoint::finish(context, prepared)?;
    blad::diagnostic!("Local unaccepted checkpoint: {commit}");
    ledger.expected_head = Some(commit);
    ledger.expected_branch = Some(prepared.branch.clone());
    ledger.baseline = checkpoint::capture(context)?;
    let head = checkpoint::ensure_clean(context, &ledger.baseline)?;
    if ledger.expected_head.as_deref() != Some(&head) {
        return Err(error(
            context,
            "HEAD changed immediately after checkpoint publication; inspect the retained checkpoint",
        ));
    }
    ledger.expected_effects = effect_digest(context)?;
    ledger.pending = None;
    save(context, ledger, secret)
}

pub(super) fn decision_preflight(context: &TaskContext, secret: &[u8]) -> Result<()> {
    if let Some(ledger) = load(context, secret)?
        && (ledger.pending.is_some()
            || ledger.checkpoint_recovery.is_some()
            || !matches!(ledger.phase, Phase::Paused | Phase::AwaitingApproval))
    {
        return Err(error(
            context,
            "decision changes require a paused continuous run with no checkpoint recovery; finish or inspect retained work first",
        ));
    }
    Ok(())
}

fn checkpoint_groups(
    tasks: &[Task],
    frequency: CommitFrequency,
) -> Result<Option<BTreeMap<String, Vec<String>>>> {
    match frequency {
        CommitFrequency::Item => item_groups(tasks).map(Some),
        CommitFrequency::Task => Ok(Some(
            tasks
                .iter()
                .map(|task| (task.id.clone(), vec![task.id.clone()]))
                .collect(),
        )),
        CommitFrequency::Component | CommitFrequency::Manual => Ok(None),
    }
}

pub(in crate::task_commands) fn item_groups(
    tasks: &[Task],
) -> Result<BTreeMap<String, Vec<String>>> {
    let stems = tasks
        .iter()
        .filter(|task| task.item.is_none())
        .filter_map(|task| item_stem(&task.id))
        .collect::<BTreeSet<_>>();
    let test_stems = tasks
        .iter()
        .filter(|task| {
            task.item.is_none() && matches!(task.kind, TaskKind::Test | TaskKind::ContractTest)
        })
        .filter_map(|task| item_stem(&task.id))
        .collect::<BTreeSet<_>>();
    let mut groups = BTreeMap::<String, Vec<String>>::new();
    for task in tasks {
        if let Some(item) = &task.item {
            groups
                .entry(item.clone())
                .or_default()
                .push(task.id.clone());
            continue;
        }
        let enclosing_test =
            if matches!(task.kind, TaskKind::Implementation | TaskKind::ContractTest) {
                test_stems
                    .iter()
                    .filter(|stem| {
                        !stem.is_empty()
                            && (task.id.as_str() == stem.as_str()
                                || task.id.starts_with(&format!("{stem}-")))
                    })
                    .max_by_key(|stem| stem.len())
                    .cloned()
            } else {
                None
            };
        let stem = enclosing_test.or_else(|| item_stem(&task.id)).or_else(|| {
            stems
                .iter()
                .filter(|stem| {
                    !stem.is_empty()
                        && (task.id.as_str() == stem.as_str()
                            || task.id.starts_with(&format!("{stem}-")))
                })
                .max_by_key(|stem| stem.len())
                .cloned()
        });
        if stem.is_none() && task.status == TaskStatus::Completed {
            continue;
        }
        let stem = stem.ok_or_else(|| KvistError::UnassignedCheckpointItem {
            task_id: task.id.clone(),
        })?;
        groups.entry(stem).or_default().push(task.id.clone());
    }
    Ok(groups)
}

fn item_stem(id: &str) -> Option<String> {
    SUFFIXES.iter().find_map(|suffix| {
        if id == *suffix {
            Some(String::new())
        } else {
            id.strip_suffix(suffix)
                .and_then(|prefix| prefix.strip_suffix('-'))
                .map(str::to_owned)
        }
    })
}

pub(in crate::task_commands) fn definition_digest(queue: &TaskQueue) -> Result<String> {
    let definitions = queue
        .tasks
        .iter()
        .map(|task| {
            (
                &task.id,
                &task.item,
                &task.title,
                &task.description,
                &task.context,
                &task.purpose,
                &task.expected_outcome,
                task.kind,
                &task.depends_on,
                &task.requirements,
                &task.regression_tests,
            )
        })
        .collect::<Vec<_>>();
    let binding = (
        &queue.component.requirements_revision,
        &queue.component.contract_revision,
        &queue.component.design_revision,
        &queue.component.parent_contract,
        definitions,
    );
    let regressions = queue
        .tasks
        .iter()
        .filter(|task| !task.regression_tests.is_empty())
        .map(|task| (&task.id, &task.regression_tests))
        .collect::<Vec<_>>();
    let required_reads = queue
        .tasks
        .iter()
        .filter(|task| !task.required_read_paths.is_empty())
        .map(|task| (&task.id, &task.required_read_paths))
        .collect::<Vec<_>>();
    if !required_reads.is_empty() {
        serde_json::to_vec(&(binding, regressions, required_reads))
    } else if regressions.is_empty() {
        serde_json::to_vec(&binding)
    } else {
        serde_json::to_vec(&(binding, regressions))
    }
    .map(|bytes| digest(&bytes))
    .map_err(|error| KvistError::AgentEvidenceFailed {
        reason: format!("cannot record task definitions: {error}"),
    })
}

fn effect_digest(context: &TaskContext) -> Result<String> {
    let mut hashes = Vec::new();
    for path in ["src", "tests", "IMPL.md", REVIEW_PATH] {
        hashes.push((path, digest_path_tree(&context.component_dir.join(path))?));
    }
    if let Some(suite) = crate::contract_tests::root(&context.project_dir, &context.component_dir)?
        && crate::contract_tests::metadata(&suite)?.is_some()
    {
        hashes.push(("contract_tests", digest_scope(&suite, true)?));
    }
    serde_json::to_vec(&hashes)
        .map(|bytes| digest(&bytes))
        .map_err(|err| error(context, &format!("cannot record continuous effects: {err}")))
}

const EFFECTS_CHANGED: &str = "Continuous-run files differ from recorded execution; inspect retained effects before continuing.";

fn tag(ledger: &Ledger, secret: &[u8]) -> Result<String> {
    let mut value =
        serde_json::to_value(ledger).map_err(|error| KvistError::AgentEvidenceFailed {
            reason: error.to_string(),
        })?;
    value["authentication_tag"] = Value::String(String::new());
    let bytes = serde_json::to_vec(&value).map_err(|error| KvistError::AgentEvidenceFailed {
        reason: error.to_string(),
    })?;
    Ok(format!("hmac-sha256:{}", hmac_sha256(secret, &bytes)))
}

fn tag_struct_order(ledger: &Ledger, secret: &[u8]) -> Result<String> {
    let encoded =
        serde_json::to_string(ledger).map_err(|error| KvistError::AgentEvidenceFailed {
            reason: error.to_string(),
        })?;
    let current_field = format!(
        "\"authentication_tag\":{}",
        serde_json::to_string(&ledger.authentication_tag).map_err(|error| {
            KvistError::AgentEvidenceFailed {
                reason: error.to_string(),
            }
        })?
    );
    let cleared = match encoded.rsplit_once(&current_field) {
        Some((before, after)) => format!("{before}\"authentication_tag\":\"\"{after}"),
        None => encoded,
    };
    Ok(format!(
        "hmac-sha256:{}",
        hmac_sha256(secret, cleared.as_bytes())
    ))
}

fn load(context: &TaskContext, secret: &[u8]) -> Result<Option<Ledger>> {
    checked_directory(&context.component_dir.join(".kvist"))?;
    read_ledger(context, secret)
}

fn read_ledger(context: &TaskContext, secret: &[u8]) -> Result<Option<Ledger>> {
    let path = context.component_dir.join(LEDGER_PATH);
    let metadata = match fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect continuous ledger",
                path,
                source,
            });
        }
    };
    let bytes = read_bounded_regular_file(&path, &metadata, MAX_LEDGER_BYTES)?;
    decode_ledger(context, &bytes, secret).map(Some)
}

fn decode_ledger(context: &TaskContext, bytes: &[u8], secret: &[u8]) -> Result<Ledger> {
    let ledger: Ledger = serde_json::from_slice(bytes)
        .map_err(|err| error(context, &format!("invalid continuous ledger: {err}")))?;
    if ledger.version != LEDGER_VERSION
        || (tag(&ledger, secret)? != ledger.authentication_tag
            && tag_struct_order(&ledger, secret)? != ledger.authentication_tag)
    {
        return Err(error(
            context,
            "continuous ledger version/authentication failed; inspect retained state, do not delete recovery evidence",
        ));
    }
    Ok(ledger)
}

fn save(context: &TaskContext, ledger: &mut Ledger, secret: &[u8]) -> Result<()> {
    checked_directory(&context.component_dir.join(".kvist"))?;
    ledger.authentication_tag = tag(ledger, secret)?;
    let text = serde_json::to_string_pretty(ledger)
        .map_err(|err| error(context, &format!("cannot encode continuous ledger: {err}")))?;
    if text.len() as u64 > MAX_LEDGER_BYTES {
        return Err(error(
            context,
            "continuous ledger exceeds the bounded file size; split the component",
        ));
    }
    replace_file_atomically(&context.component_dir.join(LEDGER_PATH), &text)?;
    sync_directory(&context.component_dir.join(".kvist"))
}

pub(super) fn checked_directory(path: &Path) -> Result<()> {
    match fs::create_dir(path) {
        Ok(()) => sync_directory(
            path.parent()
                .ok_or_else(|| journal_error(path, "missing directory parent"))?,
        )?,
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(source) => {
            return Err(KvistError::Io {
                operation: "create continuous evidence directory",
                path: path.to_path_buf(),
                source,
            });
        }
    }
    let metadata = fs::symlink_metadata(path).map_err(|source| KvistError::Io {
        operation: "inspect continuous evidence directory",
        path: path.to_path_buf(),
        source,
    })?;
    if is_link_like(&metadata) || !metadata.is_dir() {
        return Err(journal_error(
            path,
            "continuous evidence directory must be a real, non-link directory",
        ));
    }
    Ok(())
}

fn error(context: &TaskContext, reason: &str) -> KvistError {
    journal_error(&context.component_dir.join(LEDGER_PATH), reason)
}

fn retained_run_error(context: &TaskContext, reason: &str) -> KvistError {
    let command = recovery::command(&context.component_path);
    let keep = recovery::keep_work_command(&context.component_path);
    error(
        context,
        &format!(
            "{reason}\nInspect with `{command}`, or preview `{keep}` to retain current files in a replacement run when no checkpoint is prepared."
        ),
    )
}

pub(in crate::task_commands) fn record_final_state(
    context: &TaskContext,
    queue: &TaskQueue,
    config: &crate::config::ProjectConfig,
) -> Result<()> {
    checked_directory(&context.component_dir.join(".kvist"))?;
    checked_directory(&context.component_dir.join(REVIEW_PATH))?;
    let reports = queue
        .tasks
        .iter()
        .filter(|task| task.kind.is_review())
        .map(|task| format!("{}.json", task.id))
        .collect::<Vec<_>>();
    let text = serde_json::to_string_pretty(&serde_json::json!({
        "schema_version":1,
        "state":"awaiting-approval",
        "human_acceptance":false,
        "task_definition_digest":definition_digest(queue)?,
        "queue_digest":current_queue_digest(&context.component_dir)?,
        "source_evidence_digest":source_snapshot(context.source())?.digest,
        "review_report_paths":reports,
        "notice":"Execution and checkpoint commits are not human acceptance. Inspect observed evidence and resolve any discrepancies before approval."
    })).map_err(|err| error(context, &err.to_string()))?;
    replace_file_atomically(
        &context
            .component_dir
            .join(REVIEW_PATH)
            .join("component.json"),
        &text,
    )?;
    let markdown = attention::redact(
        &attention::review_index(context, &reports)?,
        &evidence_redactions(config),
    )?;
    replace_file_atomically(
        &context.component_dir.join(REVIEW_PATH).join("component.md"),
        &markdown,
    )?;
    sync_directory(&context.component_dir.join(REVIEW_PATH))
}

pub(super) struct ReviewOptions<'a> {
    pub(super) attempt_id: &'a str,
    pub(super) replay_target: Option<&'a str>,
    pub(super) replay_artifact: Option<&'a str>,
    pub(super) stream: bool,
    pub(super) allow_control: bool,
    pub(super) reverified: &'a [checkpoint::shelves::ReplayVerification],
    pub(super) mode: TaskRunMode<'a>,
    pub(super) probe: &'a crate::sandbox::SandboxProbe,
    pub(super) policy_identity: &'a str,
}

pub(super) fn review_artifact_key(task_id: &str, attempt: &str, replay: Option<&str>) -> String {
    match replay {
        Some(target) => format!("{task_id}.{attempt}.replay-{target}"),
        None => format!("{task_id}.{attempt}"),
    }
}

pub(super) fn execute_review(
    context: &TaskContext,
    source_tree: TaskSource<'_>,
    config: &crate::config::ProjectConfig,
    task: &Task,
    profile: &crate::config::AgentProfile,
    role: crate::config::Role,
    options: ReviewOptions<'_>,
) -> Result<crate::agent::AgentRunResult> {
    let redactions = evidence_redactions(config);
    let mut public_api = crate::authoring::dependencies::DependencySources::default();
    if is_rust_verification(source_tree.project_dir) {
        let sandbox =
            config
                .sandbox
                .as_ref()
                .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
                    reason: "sandbox configuration is absent".into(),
                })?;
        let runner = crate::sandbox::runner_identity(sandbox, &context.project_dir, config.vcs)?;
        if runner.digest != options.probe.runner_digest {
            return Err(KvistError::SandboxUnavailable {
                runner: sandbox.runner.clone(),
                reason: "the Rustdoc runner changed after the approved capability probe".into(),
            });
        }
        add_task_public_api(
            context,
            config,
            sandbox,
            crate::vendor_command::ProtectedCargoAdmission {
                vcs: config.vcs,
                runner: &runner,
                backend: &options.probe.backend,
                policy_identity: options.policy_identity,
            },
            source_tree,
            &mut public_api,
        )?;
    }
    let attempt_id = options.attempt_id;
    let artifact = review_artifact_key(
        &task.id,
        attempt_id,
        options.replay_artifact.or(options.replay_target),
    );
    let mut session = crate::agent::review::ReviewSession::new(
        profile,
        role,
        &context.component_dir,
        (&task.id, options.replay_target.map(|_| artifact.as_str())),
        options.stream,
        options.allow_control,
        redactions.clone(),
    )?;
    let mut retained_observation = None;
    let outcome = (|| {
        let scopes = verification_source_scopes(source_tree)?;
        let mut scope = evidence::Scope::load(context, task, options.reverified, &scopes)?;
        let refresh_verification = task.kind == TaskKind::ComplianceReview
            || (matches!(task.kind, TaskKind::SourceReview | TaskKind::SecurityAudit)
                && is_rust_verification(source_tree.project_dir));
        let verification_scopes = refresh_verification.then_some(&scopes);
        let SourceSnapshot {
            digest: source_digest,
            mut files,
        } = source_snapshot(source_tree)?;
        if let Some(scopes) = verification_scopes {
            scope.refresh_named_cases(
                context,
                source_tree,
                config,
                task,
                &options,
                (&source_digest, scopes),
                (&session.log_path(), session.cancellation()),
            )?;
        }
        let public_tests = if task.kind == TaskKind::ComplianceReview {
            let suite = crate::contract_tests::relative_to_project(
                source_tree.project_dir,
                source_tree.component_dir,
            )?;
            files
                .iter()
                .filter(|(path, _)| {
                    suite.as_deref().is_some_and(|suite| {
                        crate::contract_tests::immediate_file(suite, Path::new(path))
                    })
                })
                .map(|(path, text)| (path.clone(), text.clone()))
                .collect()
        } else {
            BTreeMap::new()
        };
        // Source review and security audit also receive the approved
        // intent documents (digest-checked against the queue revisions),
        // so a reviewer can judge source against intent instead of
        // reporting "CONTRACT.md is not available in this phase". The
        // compliance comparison phase stays source-blind by design.
        if matches!(task.kind, TaskKind::SourceReview | TaskKind::SecurityAudit) {
            let queue = read_queue(&context.component_dir)?;
            for (name, revision) in [
                ("REQUIREMENTS.md", &queue.component.requirements_revision),
                ("CONTRACT.md", &queue.component.contract_revision),
                ("DESIGN.md", &queue.component.design_revision),
            ] {
                let path = context.component_dir.join(name);
                let metadata = fs::symlink_metadata(&path).map_err(|source| KvistError::Io {
                    operation: "inspect review intent",
                    path: path.clone(),
                    source,
                })?;
                let mut budget = ScopeHashBudget::default();
                let bytes = read_bounded_scope_file(&path, &metadata, &mut budget)?;
                let text = String::from_utf8(bytes).map_err(|_| {
                    review_evidence_error(format!("review intent {name} is not UTF-8"))
                })?;
                if digest(text.as_bytes()) != *revision {
                    return Err(review_evidence_error(format!(
                        "approved intent {name} changed after the queue revision was recorded; revalidate before review"
                    )));
                }
                files.insert(name.to_owned(), text);
            }
        }
        // When the task depends on another component's task, the
        // reviewer needs that component's contract to judge the
        // integration: add its CONTRACT.md (read-only, digest-free —
        // it is evidence, not a revision gate) under a namespaced
        // key. Without this, a cross-component task is reviewed
        // blind to the interface it consumes.
        for dep in task
            .depends_on
            .iter()
            .filter_map(|entry| crate::task_queue::DependencyRef::parse(entry))
            .filter(|dep| !dep.is_local())
        {
            let dep_dir = source_tree
                .project_dir
                .join(&dep.component)
                .join("CONTRACT.md");
            if let Ok(text) = fs::read_to_string(&dep_dir) {
                files.insert(format!("{}/CONTRACT.md", dep.component), text);
            }
        }
        let mut source = scope.source(files, &redactions).with_source_inspection();
        let source_phase = match task.kind {
            TaskKind::SourceReview => Some("source-only-quality"),
            TaskKind::SecurityAudit => Some("source-only-security"),
            _ => None,
        };
        let (observed, mut report) = if let Some(phase) = source_phase {
            source.add("component_path", serde_json::json!(context.component_path));
            (
                None,
                session.request_review(
                    phase,
                    &mut source.with_public_api(&public_api),
                    Some(task),
                )?,
            )
        } else {
            let mut observed =
                session.request_review("source-only-observation", &mut source, None)?;
            observed.redact_for_evidence("source-only-observation", &redactions)?;
            checked_directory(&context.component_dir.join(".kvist"))?;
            checked_directory(&context.component_dir.join(REVIEW_PATH))?;
            let observation_path = context
                .component_dir
                .join(REVIEW_PATH)
                .join(format!("{artifact}.observation.json"));
            let mut observed_evidence = serde_json::json!({
                "schema_version":1, "source_digest":source_digest,
                "phase":"source-only-observation", "observed":observed,
                "human_acceptance":false,
            });
            if let Some(target) = options.replay_target {
                observed_evidence["replay_target"] = serde_json::json!(target);
            }
            let observation = serde_json::to_string_pretty(&observed_evidence).map_err(|err| {
                review_evidence_error(format!("encode source-only observation: {err}"))
            })?;
            write_new_file_atomically(&observation_path, &observation)?;
            let observed_impl = format!(
                "<!-- kvist-implementation-record-version: 1 -->\n# Component Implementation Record\n\n## Observed public contract\n\n{}\n\n## Observed requirements and constraints\n\nOnly source/test evidence was supplied. This is observation, not acceptance.\n\n## Observed internal design and failure paths\n\nSource evidence digest: {source_digest}\n\nSee the independent report for observations and evidence limitations.\n",
                observed.report
            );
            let record_path = if source_tree.project_dir == context.project_dir {
                let path = context.component_dir.join("IMPL.md");
                replace_file_atomically(&path, &observed_impl)?;
                path
            } else {
                let path = context
                    .component_dir
                    .join(REVIEW_PATH)
                    .join(format!("{artifact}.IMPL.md"));
                write_new_file_atomically(&path, &observed_impl)?;
                path
            };
            sync_directory(&context.component_dir.join(REVIEW_PATH))?;
            retained_observation = Some((observation_path, record_path));
            let mut intent = BTreeMap::new();
            let mut budget = ScopeHashBudget::default();
            for name in ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md"] {
                let path = context.component_dir.join(name);
                let metadata = fs::symlink_metadata(&path).map_err(|source| KvistError::Io {
                    operation: "inspect comparison intent",
                    path: path.clone(),
                    source,
                })?;
                let bytes = read_bounded_scope_file(&path, &metadata, &mut budget)?;
                intent.insert(
                    name.to_owned(),
                    String::from_utf8(bytes).map_err(|err| {
                        review_evidence_error(format!(
                            "comparison intent {name} is not UTF-8: {err}"
                        ))
                    })?,
                );
            }
            let root_path = context.project_dir.join("ROOT_CONTRACT.md");
            let root_metadata =
                fs::symlink_metadata(&root_path).map_err(|source| KvistError::Io {
                    operation: "inspect comparison global constraints",
                    path: root_path.clone(),
                    source,
                })?;
            let root = read_bounded_scope_file(&root_path, &root_metadata, &mut budget)?;
            intent.insert(
                "ROOT_CONTRACT.md".to_owned(),
                String::from_utf8(root).map_err(|err| {
                    review_evidence_error(format!(
                        "comparison ROOT_CONTRACT.md is not UTF-8: {err}"
                    ))
                })?,
            );
            let queue = read_queue(&context.component_dir)?;
            if queue.component.parent_contract.is_some() {
                let (parent, _) = discovery::find_parent_component_dir(
                    &context.project_dir.join(&config.component_root),
                    &context.component_path,
                )?;
                let path = parent.join("CONTRACT.md");
                let metadata = fs::symlink_metadata(&path).map_err(|source| KvistError::Io {
                    operation: "inspect comparison parent contract",
                    path: path.clone(),
                    source,
                })?;
                let bytes = read_bounded_scope_file(&path, &metadata, &mut budget)?;
                intent.insert(
                    "PARENT_CONTRACT.md".to_owned(),
                    String::from_utf8(bytes).map_err(|err| {
                        review_evidence_error(format!(
                            "comparison parent CONTRACT.md is not UTF-8: {err}"
                        ))
                    })?,
                );
            }
            let mut evidence = scope
                .comparison(intent, public_tests, task, &observed.report, &redactions)?
                .with_public_api(&public_api);
            evidence.add("component_path", serde_json::json!(context.component_path));
            if let Some(scopes) = verification_scopes {
                require_current_verification_scopes(source_tree, scopes).map_err(|error| {
                    KvistError::ReviewVerificationHold {
                        reason: format!("review inputs changed before comparison: {error}"),
                    }
                })?;
            }
            let report =
                session.request_review("independent-comparison", &mut evidence, Some(task))?;
            (Some(observed), report)
        };
        let phase = source_phase.unwrap_or("independent-comparison");
        report.redact_for_evidence(phase, &redactions)?;
        if let Some(scopes) = verification_scopes {
            require_current_verification_scopes(source_tree, scopes).map_err(|error| {
                KvistError::ReviewVerificationHold {
                    reason: format!(
                        "review inputs changed; retry verification and review: {error}"
                    ),
                }
            })?;
        }
        if source_snapshot(source_tree)?.digest != source_digest {
            return Err(review_evidence_error(
                "source/test evidence changed during independent review; retained reports are not current and work must be reviewed again",
            ));
        }
        checked_directory(&context.component_dir.join(".kvist"))?;
        let review_dir = context.component_dir.join(REVIEW_PATH);
        checked_directory(&review_dir)?;
        let latest = review_dir.join(format!("{}.json", task.id));
        let attempt_json = format!("{artifact}.json");
        let attempt_markdown = format!("{artifact}.md");
        let recorded_at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
        let mut evidence = serde_json::json!({
            "schema_version":1, "task_id":task.id, "attempt_id":attempt_id, "source_digest":source_digest,
            "recorded_at":recorded_at, "phase":phase, "item":task.public_id(),
            "observed":observed, "comparison_or_audit":report,
            "human_acceptance":false,
        });
        if !scope.named_cases().is_empty() {
            evidence["named_contract_verification"] = serde_json::json!(scope.named_cases());
        }
        if !scope.prerequisite_verification().is_empty() {
            evidence["prerequisite_verification"] =
                serde_json::json!(scope.prerequisite_verification());
        }
        if let Some(target) = options.replay_target {
            evidence["replay_target"] = serde_json::json!(target);
        }
        let encoded = serde_json::to_string_pretty(&evidence).map_err(|err| {
            review_evidence_error(format!("encode independent review report: {err}"))
        })?;
        if encoded.len() as u64 > MAX_SCOPE_FILE_BYTES {
            return Err(review_evidence_error(format!(
                "encoded independent review evidence is {} bytes, exceeding the {MAX_SCOPE_FILE_BYTES}-byte file limit",
                encoded.len()
            )));
        }
        let mut markdown = attention::review(
            context,
            &task.id,
            attempt_id,
            &recorded_at,
            &source_digest,
            observed.as_ref(),
            &report,
        );
        if observed.is_some() && source_tree.project_dir != context.project_dir {
            markdown.push_str(&format!(
                "\nProposed implementation record (not installed): [{artifact}.IMPL.md]({artifact}.IMPL.md).\n"
            ));
        }
        let markdown = attention::redact(&markdown, &redactions)?;
        let decision_required = report.has_decision();
        let mut transcript = attention::redact(
            &format!(
                "{}{}\n\n{}",
                report.decision_markdown(),
                observed
                    .as_ref()
                    .map_or("", |report| report.report.as_str()),
                report.report
            ),
            &redactions,
        )?;
        const TRANSCRIPT_BYTES: usize = 65_536;
        if transcript.len() > TRANSCRIPT_BYTES {
            let notice = attention::redact(
                &format!("\n\nReview excerpt; full report: {REVIEW_PATH}/{attempt_markdown}."),
                &redactions,
            )?;
            truncate_utf8(
                &mut transcript,
                TRANSCRIPT_BYTES.saturating_sub(notice.len()),
            );
            transcript.push_str(&notice);
        }
        write_new_file_atomically(&review_dir.join(attempt_json), &encoded)?;
        write_new_file_atomically(&review_dir.join(attempt_markdown), &markdown)?;
        if options.replay_target.is_none() {
            replace_file_atomically(&latest, &encoded)?;
            replace_file_atomically(&latest.with_extension("md"), &markdown)?;
        }
        sync_directory(&review_dir)?;
        Ok(crate::agent::AgentRunResult {
            success: !decision_required,
            surfaced_decision: decision_required,
            information_blocked: false,
            verify_existing: false,
            tokens_input: None,
            tokens_output: None,
            log_path: session.log_path(),
            stdout: transcript,
            stderr: String::new(),
            timed_out: false,
            output_limit_exceeded: false,
            halt_scheduling: false,
            surfaced_decisions: Vec::new(),
        })
    })();
    let cancelled = outcome.as_ref().is_err_and(|error| {
        matches!(error, KvistError::ReviewCancelled { .. })
            || (session.is_cancelled()
                && crate::agent::error_stop(error) == sav::runtime::StopReason::Cancelled)
    });
    let disposition = match &outcome {
        Ok(result) if result.surfaced_decision => "awaiting-decision",
        Ok(_) => "completed",
        Err(_) if cancelled => "cancelled",
        Err(_) => "failed",
    };
    let finished = session.finish(disposition, outcome.as_ref().err());
    let retained = retained_observation.map(|(path, record)| {
        redact_bounded(
            format!(
                "Source-only observation retained at {}; implementation record at {}.",
                path.display(),
                record.display()
            ),
            &redactions,
            4096,
        )
    });
    match (outcome, finished) {
        (Err(_), Ok(())) if cancelled => {
            if let Some(message) = retained {
                blad::diagnostic!("{message}");
            }
            Err(KvistError::ReviewCancelled {
                log: session.log_path(),
            })
        }
        (Err(error @ KvistError::ReviewReportInvalid { .. }), Ok(())) => {
            let mut reason = error.to_string();
            if let Some(message) = retained {
                reason.push('\n');
                reason.push_str(&message);
            }
            Ok(crate::agent::AgentRunResult {
                success: false,
                surfaced_decision: false,
                information_blocked: false,
                verify_existing: false,
                tokens_input: None,
                tokens_output: None,
                log_path: session.log_path(),
                stdout: String::new(),
                stderr: reason,
                timed_out: false,
                output_limit_exceeded: false,
                halt_scheduling: false,
                surfaced_decisions: Vec::new(),
            })
        }
        (Ok(result), Ok(())) => Ok(result),
        (Err(error), Ok(())) | (Ok(_), Err(error)) => {
            if let Some(message) = retained {
                blad::diagnostic!("{message}");
            }
            Err(error)
        }
        (Err(error), Err(other)) => Err(KvistError::AgentEvidenceFailed {
            reason: format!(
                "{error}; retaining independent review diagnostics also failed: {other}"
            ),
        }),
    }
}

fn review_evidence_error(reason: impl Into<String>) -> KvistError {
    KvistError::AgentEvidenceFailed {
        reason: reason.into(),
    }
}

struct SourceSnapshot {
    digest: String,
    files: BTreeMap<String, String>,
}

pub(super) fn review_source_digest(source: TaskSource<'_>) -> Result<String> {
    Ok(source_snapshot(source)?.digest)
}

fn source_snapshot(source: TaskSource<'_>) -> Result<SourceSnapshot> {
    let mut budget = ScopeHashBudget::default();
    let mut pending = vec![(source.component_dir.to_path_buf(), 0, false)];
    let suite = crate::contract_tests::root(source.project_dir, source.component_dir)?;
    if let Some(suite) = &suite {
        pending.push((suite.clone(), 0, true));
    }
    let mut identities = BTreeMap::new();
    let mut files = BTreeMap::new();
    while let Some((path, depth, external)) = pending.pop() {
        let metadata = match fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect review source",
                    path,
                    source,
                });
            }
        };
        let local = path.strip_prefix(source.component_dir).ok();
        if !external && !metadata.is_dir() && !local.is_some_and(review_source_file) {
            continue;
        }
        if is_link_like(&metadata) || depth > MAX_SCOPE_DEPTH {
            return Err(journal_error(
                &path,
                "review sources must be bounded and non-link",
            ));
        }
        if metadata.is_dir() {
            let entries = scope_entries(&path, &mut budget, external)?;
            if depth > 0
                && entries.iter().any(|(name, _)| {
                    matches!(
                        name.as_str(),
                        "REQUIREMENTS.md" | "CONTRACT.md" | "DESIGN.md" | "TODOS.yaml" | "IMPL.md"
                    )
                })
            {
                continue;
            }
            for (name, child) in entries {
                if name.starts_with('.')
                    || matches!(
                        name.as_str(),
                        "target" | "node_modules" | "vendor" | "dist" | "__pycache__"
                    )
                    || (!external && suite.as_ref() == Some(&child))
                {
                    continue;
                }
                pending.push((child, depth + 1, external));
            }
        } else {
            let name = path
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(|| journal_error(&path, "review path is not UTF-8"))?;
            if [
                "REQUIREMENTS.md",
                "CONTRACT.md",
                "DESIGN.md",
                "TODOS.yaml",
                "IMPL.md",
                "ROOT_CONTRACT.md",
                "ARCHITECTURE.md",
                "VISION.md",
            ]
            .contains(&name)
            {
                continue;
            }
            let bytes = read_bounded_scope_file(&path, &metadata, &mut budget)?;
            let root = if external {
                source.project_dir
            } else {
                source.component_dir
            };
            let relative = path.strip_prefix(root).map_err(|err| {
                review_evidence_error(format!("resolve component-relative review source: {err}"))
            })?;
            let relative = relative
                .to_str()
                .ok_or_else(|| journal_error(&path, "review path is not UTF-8"))?;
            if identities
                .insert(relative.to_owned(), digest(&bytes))
                .is_some()
            {
                return Err(review_evidence_error(format!(
                    "component and external contract source have the same review path `{relative}`"
                )));
            }
            if let Ok(text) = String::from_utf8(bytes) {
                files.insert(relative.to_owned(), text);
            }
        }
    }
    Ok(SourceSnapshot {
        digest: digest(serde_json::json!(identities).to_string().as_bytes()),
        files,
    })
}

fn review_source_file(relative: &Path) -> bool {
    let scope = relative
        .components()
        .next()
        .and_then(|part| part.as_os_str().to_str());
    if matches!(
        scope,
        Some(
            "src"
                | "tests"
                | "benches"
                | "examples"
                | "include"
                | "lib"
                | "app"
                | "cmd"
                | "internal"
                | "pkg"
                | "scripts"
        )
    ) {
        return true;
    }
    let name = relative.file_name().and_then(|name| name.to_str());
    matches!(
        name,
        Some(
            "Cargo.toml"
                | "CMakeLists.txt"
                | "Makefile"
                | "go.mod"
                | "package.json"
                | "pyproject.toml"
        )
    ) || matches!(
        relative.extension().and_then(|ext| ext.to_str()),
        Some(
            "rs" | "go"
                | "py"
                | "pyi"
                | "js"
                | "jsx"
                | "mjs"
                | "cjs"
                | "ts"
                | "tsx"
                | "mts"
                | "cts"
                | "c"
                | "h"
                | "cc"
                | "cpp"
                | "cxx"
                | "hh"
                | "hpp"
                | "hxx"
                | "cmake"
        )
    )
}

#[cfg(test)]
mod tests;
