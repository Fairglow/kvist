use crate::cli::ShelfRecoveryAction;
use crate::config::ProjectConfig;
use crate::task_commands::{
    CheckpointBlocker, checked_execution_approval, continuous, load_existing_recovery_secret,
};
use crate::task_queue::TaskQueue;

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
            }));
        }
    };
    if records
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
            State::Published { commit, .. } if groups.contains_key(item) => {
                let result = target
                    .as_ref()
                    .map_err(|error| fail(error.to_string()))
                    .and_then(|target| {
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
            State::Published { .. } => continue,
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
                            "Restart recorded; the next eligible phase starts from committed inputs.",
                        );
                    }
                    if record.binding.base == store.binding.base {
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
                        return Ok(if schedule::completed(queue, phases) {
                            "All phases are parked; local publication has not completed."
                        } else {
                            "Saved at the publishing target; exact effects are checked again before dispatch."
                        });
                    }
                    let (_, paths) = schedule::replay_inputs(&store, queue, phases)?;
                    store.plan_replay(&paths)?;
                    Ok(
                        "Disjoint target advance; fresh private verification is required before reuse.",
                    )
                })();
                match result {
                    Ok(reason) => report("parked", reason.into(), None),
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
    let blocks_run = shelves.iter().any(|entry| entry.state == "fenced")
        || (!config.task_run.detached_shelves && !shelves.is_empty());
    if !blocks_run
        && let (Some(Ok((policy, _))), Ok(target)) = (&policy, &target)
        && let Some(item) = groups.keys().next()
    {
        let tree = tree::entries(context, &target.base)?;
        let store = Store::at_target(
            context,
            None,
            &secret,
            (item, &definition, &policy.approval_digest),
            target,
            0,
        )?;
        let committed = store.committed_queue(&tree)?;
        if queue::compatible_queue(&committed, queue, &definition).is_ok() {
            for task in crate::task_queue::current_phases(&queue.tasks) {
                if crate::task_commands::task_is_ready(task, &queue.tasks)
                    && let Some((item, _)) =
                        groups.iter().find(|(_, phases)| phases.contains(&task.id))
                    && !dispatch::released_dependencies(
                        item,
                        task,
                        queue,
                        &committed,
                        &unpublished(&records),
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
    }
    Ok(
        (!shelves.is_empty()).then_some(CheckpointBlocker::Detached {
            shelves,
            blocks_run,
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
    Ok(records.iter().any(|(item, record)| match record.state {
        State::Published { .. } | State::Fresh => false,
        State::Parked { .. } => groups
            .get(item)
            .is_none_or(|phases| schedule::completed(queue, phases)),
        _ => true,
    }))
}
