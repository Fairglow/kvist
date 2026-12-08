use crate::cli::ShelfRecoveryAction;
use crate::config::ProjectConfig;
use crate::task_commands::{
    CheckpointBlocker, checked_execution_approval, continuous, current_queue_digest,
    load_existing_recovery_secret,
};
use crate::task_queue::{TaskQueue, TaskStatus};

use super::*;

#[derive(Serialize)]
pub(crate) struct ShelfStatus {
    pub(crate) item: Option<String>,
    pub(crate) state: &'static str,
    pub(crate) reason: String,
    pub(crate) recovery: Option<String>,
}

impl ShelfStatus {
    pub(crate) fn label(&self) -> String {
        match &self.item {
            Some(item) => format!("{item}: {}", self.state),
            None => self.state.to_owned(),
        }
    }
}

pub(in crate::task_commands) fn inspect(
    context: &TaskContext,
    queue: &TaskQueue,
    config: &ProjectConfig,
    dispatch: bool,
) -> Result<Option<CheckpointBlocker>> {
    let records = match retained(context) {
        Ok(records) => records,
        Err(error) => {
            return Ok(Some(CheckpointBlocker::Detached {
                shelves: vec![ShelfStatus {
                    item: None,
                    state: "fenced",
                    reason: error.to_string(),
                    recovery: None,
                }],
                blocks_run: true,
                blocked_tasks: BTreeSet::new(),
            }));
        }
    };
    if records.is_empty() && !dispatch
        || records
            .values()
            .all(|record| matches!(record.state, State::Published { .. }))
            && !config.task_run.detached_shelves
    {
        return Ok(None);
    }
    let definition = continuous::definition_digest(queue)?;
    let groups = continuous::item_groups(&queue.tasks)?;
    let mut shelves = Vec::new();
    let target = Target::attached(context);
    let policy = config
        .task_run
        .detached_shelves
        .then(|| checked_execution_approval(&context.project_dir, config));
    let secret = (!records.is_empty() || matches!(&policy, Some(Ok(_))))
        .then(load_existing_recovery_secret)
        .transpose()?
        .unwrap_or_default();
    for (item, record) in &records {
        let report = |state, reason: String, action: Option<ShelfRecoveryAction>| ShelfStatus {
            item: Some(item.clone()),
            state,
            reason,
            recovery: action.map(|action| recovery::command(&context.component_path, item, action)),
        };
        let status = match &record.state {
            State::Published { commit, .. } => {
                let Some(phases) = groups.get(item) else {
                    continue;
                };
                let result = target
                    .as_ref()
                    .map_err(|error| fail(error.to_string()))
                    .and_then(|target| {
                        reject(
                            !schedule::completed(queue, phases),
                            "published work cannot be reopened by detached scheduling",
                        )?;
                        Store::at_target(
                            context,
                            None,
                            &secret,
                            (item, &definition, &record.binding.policy),
                            target,
                            record.generation,
                        )?
                        .require_publication(commit, &target.base)
                    });
                match result {
                    Ok(()) => continue,
                    Err(error) => report("fenced", error.to_string(), None),
                }
            }
            State::Landing { .. } => report(
                "fenced",
                "A prepared landing needs explicit recovery before this component can dispatch."
                    .into(),
                Some(ShelfRecoveryAction::Finish),
            ),
            State::Restarting { .. } => report(
                "fenced",
                "The approved restart did not finish.".into(),
                Some(ShelfRecoveryAction::Restart),
            ),
            State::Running { .. } | State::Materializing | State::Replaying => report(
                "fenced",
                "A private attempt, materialization, or replay did not reach a verified park."
                    .into(),
                Some(ShelfRecoveryAction::Restart),
            ),
            State::Parked { .. } | State::Fresh => {
                let result = (|| {
                    if let Ok(target) = &target
                        && !record.completed.is_empty()
                    {
                        let store = Store::at_target(
                            context,
                            None,
                            &secret,
                            (item, &definition, &record.binding.policy),
                            target,
                            record.generation,
                        )?;
                        let base = tree::entries(context, &target.base)?;
                        store.require_unpublished_phases(record, &store.committed_queue(&base)?)?;
                    }
                    require_reconciliation(
                        !config.task_run.detached_shelves,
                        "the detached execution policy is disabled",
                    )?;
                    let Some(Ok((approval, _))) = &policy else {
                        return Err(KvistError::DetachedShelfNeedsReconciliation {
                            reason: "the current detached execution policy is not approved".into(),
                        });
                    };
                    let target = target.as_ref().map_err(|error| {
                        KvistError::DetachedShelfNeedsReconciliation {
                            reason: format!(
                                "cannot identify the current publishing target: {error}"
                            ),
                        }
                    })?;
                    let store = Store::at_target(
                        context,
                        None,
                        &secret,
                        (item, &definition, &approval.approval_digest),
                        target,
                        record.generation,
                    )?;
                    let phases = groups.get(item).ok_or_else(|| {
                        KvistError::DetachedShelfNeedsReconciliation {
                            reason: "the delivery item is no longer in the queue".into(),
                        }
                    })?;
                    if matches!(record.state, State::Fresh) {
                        store.require_fresh_binding(record)?;
                        return Ok(
                            "Empty generation bound; the next eligible phase starts from committed inputs.",
                        );
                    }
                    let rebind = store.approved_reconciliation(record)?;
                    if record.binding.base == store.binding.base && !rebind {
                        store.require_binding(record)?;
                        let State::Parked { registration } = &record.state else {
                            return Err(fail("expected a parked shelf"));
                        };
                        let base = tree::entries(context, &record.binding.base)?;
                        let pinned = tree::entries(context, &store.saved_tree(record)?)?;
                        store.check_projection(
                            registration,
                            &record.binding.base,
                            &base,
                            &pinned,
                        )?;
                        return Ok(if record.saved.is_none() {
                            "Preflight deferred without effects; the committed projection can be reused."
                        } else if schedule::completed(queue, phases) {
                            "All phases are parked; local publication has not completed."
                        } else {
                            "Saved at the publishing target; exact effects are checked again before dispatch."
                        });
                    }
                    schedule::require_movable_handoff(&store, record, queue)?;
                    let (_, paths) = schedule::replay_inputs(&store, queue, phases)?;
                    store.plan_replay(&paths)?;
                    Ok(if rebind {
                        "Recovery approved; fresh private verification is required before reuse."
                    } else {
                        "Disjoint target advance; fresh private verification is required before reuse."
                    })
                })();
                match result {
                    Ok(reason) => report("parked", reason.into(), None),
                    Err(KvistError::DetachedShelfPublicationConflict { reason }) => report(
                        "publication conflict",
                        format!(
                            "{reason}. Inspect the commit that recorded the private phase; bulk recovery will not rewrite it."
                        ),
                        None,
                    ),
                    Err(KvistError::DetachedShelfNeedsReconciliation { reason })
                        if matches!(record.state, State::Fresh) || record.saved.is_none() =>
                    {
                        let mut status = report("needs reconciliation", reason, None);
                        status.recovery = Some("kvist recover --all".into());
                        status
                    }
                    Err(KvistError::DetachedShelfNeedsReconciliation { reason }) => report(
                        "needs reconciliation",
                        reason,
                        Some(ShelfRecoveryAction::Restart),
                    ),
                    Err(error) => report(
                        "fenced",
                        error.to_string(),
                        Some(ShelfRecoveryAction::Restart),
                    ),
                }
            }
        };
        shelves.push(status);
    }
    let mut blocks_run = shelves.iter().any(|entry| entry.state == "fenced")
        || (!config.task_run.detached_shelves && !shelves.is_empty());
    if !blocks_run
        && dispatch
        && let Some(Ok((policy, _))) = &policy
        && let Some(item) = groups.keys().next()
    {
        let target = target?;
        let store = Store::at_target(
            context,
            None,
            &secret,
            (item, &definition, &policy.approval_digest),
            &target,
            0,
        )?;
        match store.require_inputs(config, queue).or_else(|error| {
            if store.metadata_checkpoint(config, queue)?.is_some() {
                let tree = tree::entries(context, &target.base)?;
                Ok(store.committed_queue(&tree)?)
            } else {
                Err(error)
            }
        }) {
            Ok(committed) => {
                let unpublished = unpublished(&records);
                for task in crate::task_queue::current_phases(&queue.tasks) {
                    if crate::task_commands::task_is_ready(task, &queue.tasks)
                        && let Some((item, _)) =
                            groups.iter().find(|(_, phases)| phases.contains(&task.id))
                        && !dispatch::released_dependencies(
                            item,
                            task,
                            queue,
                            &committed,
                            &unpublished,
                        )?
                    {
                        shelves.push(ShelfStatus {
                            item: Some(item.clone()),
                            state: "waiting for publication",
                            reason: "Queue dependencies are complete, but at least one prerequisite item has not published.".into(),
                            recovery: None,
                        });
                    }
                }
            }
            Err(error) => {
                blocks_run = true;
                shelves.push(ShelfStatus {
                    item: None,
                    state: "committed inputs unavailable",
                    reason: error.to_string(),
                    recovery: None,
                });
            }
        }
    }
    let mut blocked_tasks = BTreeSet::new();
    for shelf in shelves.iter().filter(|shelf| shelf.state != "parked") {
        if let Some(phases) = shelf.item.as_ref().and_then(|item| groups.get(item)) {
            blocked_tasks.extend(
                phases
                    .iter()
                    .filter_map(|id| crate::task_commands::task_by_id(&queue.tasks, id))
                    .map(|task| task.public_id().to_owned()),
            );
        }
    }
    Ok(
        (!shelves.is_empty()).then_some(CheckpointBlocker::Detached {
            shelves,
            blocks_run,
            blocked_tasks,
        }),
    )
}

pub(in crate::task_commands) fn needs_attention(
    context: &TaskContext,
    queue: &TaskQueue,
) -> Result<bool> {
    let records = retained(context)?;
    if records.is_empty() {
        return Ok(false);
    }
    let groups = continuous::item_groups(&queue.tasks)?;
    if records.iter().any(|(item, record)| match record.state {
        State::Published { .. } | State::Fresh => false,
        State::Parked { .. } => groups
            .get(item)
            .is_none_or(|phases| record.saved.is_some() && schedule::completed(queue, phases)),
        _ => true,
    }) {
        return Ok(true);
    }
    if !crate::config::load(&context.project_dir)?
        .task_run
        .detached_shelves
    {
        return Ok(false);
    }
    let target = Target::attached(context)?;
    for (item, record) in &records {
        if let State::Published { registration, .. } = &record.state
            && record.binding.branch == target.branch
        {
            let slot = target.scope.directory.join(hash_key(item)?);
            let checkout = checkout_path(&slot, record.generation, &record.binding.base);
            if path_metadata(&checkout)?.is_some() || path_metadata(&registration.admin)?.is_some()
            {
                return Ok(true);
            }
        }
    }
    Ok(queue
        .tasks
        .iter()
        .all(|task| task.status == TaskStatus::Completed)
        && unpublished(&records).is_empty()
        && !final_state_current(context)?)
}

pub(super) fn final_state_current(context: &TaskContext) -> Result<bool> {
    let path = context.component_dir.join(continuous::REVIEW_PATH);
    if path_metadata(&path)?.is_none() {
        return Ok(false);
    }
    let directory = open_dir(&path)?;
    let (Some(mut json), Some(markdown)) = (
        open_child(&directory, "component.json")?,
        open_child(&directory, "component.md")?,
    ) else {
        return Ok(false);
    };
    regular(&markdown, MAX_SCOPE_FILE_BYTES)?;
    let (_, bytes) = bounded_state(&mut json, MAX_SCOPE_FILE_BYTES)?;
    let report: serde_json::Value = serde_json::from_slice(&bytes)
        .map_err(|error| fail(format!("cannot read detached finalization report: {error}")))?;
    Ok(report["state"] == "awaiting-approval"
        && report["human_acceptance"] == false
        && report["queue_digest"] == current_queue_digest(&context.component_dir)?)
}
