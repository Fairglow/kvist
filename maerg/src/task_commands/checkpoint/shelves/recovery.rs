use crate::cli::ShelfRecoveryAction;
use crate::config::ProjectConfig;
use crate::task_commands::{
    RecoveryReport, checked_execution_approval,
    continuous::{definition_digest, recovery::with_recovery_lock},
    decisions, load_existing_recovery_secret, read_queue_snapshot, validate_inspection_context,
};

use super::*;

mod bulk;
pub(crate) use bulk::recover_all_shelves;

pub(crate) fn recover_task_shelf(
    project_dir: &Path,
    component: &Path,
    item: &str,
    action: ShelfRecoveryAction,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    reject(
        !valid_task_id(item),
        "expected an exact delivery item identifier",
    )?;
    let context = validate_inspection_context(project_dir, component)?;
    let command = command(&context.component_path, item, action);
    with_recovery_lock(&context, "shelf-recovery", &command, approval, |apply| {
        recover(&context, item, action, &command, apply)
    })
}

pub(super) fn command(component: &Path, item: &str, action: ShelfRecoveryAction) -> String {
    let action = match action {
        ShelfRecoveryAction::Finish => "finish",
        ShelfRecoveryAction::Abort => "abort",
        ShelfRecoveryAction::Restart => "restart",
    };
    format!(
        "kvist recover {} shelf {item} {action}",
        decisions::component_argument(component)
    )
}

fn recover(
    context: &TaskContext,
    item: &str,
    action: ShelfRecoveryAction,
    command: &str,
    apply: Option<(&str, &TaskLock)>,
) -> Result<RecoveryReport> {
    decisions::ensure_no_pending(&context.component_dir)?;
    let config = crate::config::load(&context.project_dir)?;
    let (approved, _) = checked_execution_approval(&context.project_dir, &config)?;
    reject(
        !config.task_run.detached_shelves,
        "restore the approved detached execution policy before recovering a shelf",
    )?;
    let secret = load_existing_recovery_secret()?;
    let target = Target::attached(context)?;
    let (queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
    let definition = definition_digest(&queue)?;
    let records = target.scope.records(context, || Ok(secret.clone()))?;
    let record = records
        .get(item)
        .ok_or_else(|| fail("no authenticated shelf for this item"))?;
    let store = Store::at_target(
        context,
        apply.map(|(_, lock)| lock),
        &secret,
        (item, &definition, &approved.approval_digest),
        &target,
        record.generation,
    )?;
    reject(
        store.read()?.as_ref() != Some(record),
        "shelf changed during recovery inspection",
    )?;
    if matches!(action, ShelfRecoveryAction::Restart) {
        return store.restart(
            record,
            &config,
            command,
            apply.map(|(approval, _)| approval),
            false,
            || store.require_current_policy(),
        );
    }
    let require_current = || -> Result<()> {
        store.require_current_policy()?;
        reject(
            crate::task_commands::current_queue_digest(&context.component_dir)? != queue_digest,
            "queue or execution approval changed; refresh the recovery preview",
        )
    };
    let abandon = matches!(action, ShelfRecoveryAction::Abort);
    if matches!(record.state, State::Published { .. }) && !abandon {
        if apply.is_some() {
            return Err(fail(
                "landing is already recorded as published; no recovery was applied",
            ));
        }
        return Ok(RecoveryReport::baseline_result(
            format!(
                "The landing for `{item}` is already recorded as published. An approved task run can finish pending worktree retirement."
            ),
            false,
        ));
    }
    let proof = store.landing_proof(record, abandon)?;
    let token = digest(&encode(&(
        "kvist-shelf-landing-recovery-v1",
        &store.binding,
        record,
        action,
        &queue_digest,
        &proof,
    ))?);
    require_current()?;
    let Some((supplied, _)) = apply else {
        let operation = if abandon {
            "Abandon the uninstalled preparation; keep the parked shelf and prepared images."
        } else {
            "Finish or recognize the exact local checkpoint; leave unrelated files and staging intact."
        };
        return Ok(RecoveryReport::preview(
            format!(
                "**Nothing has changed.** `{item}`: {operation}\n\nNo task will start or be accepted."
            ),
            token,
            command,
        ));
    };
    reject(
        supplied != token,
        "shelf recovery approval is stale; refresh the preview",
    )?;
    let message = if abandon {
        store.abandon_landing(record, &proof)?;
        format!("Abandoned the uninstalled preparation for `{item}`. All copies were retained.")
    } else {
        let baseline = tree::entries(context, &record.binding.base)?;
        let commit = store.recover_landing(&proof, || {
            let config = store.require_current_policy()?;
            store.require_controlled_inputs(&config, &queue, &baseline)
        })?;
        store.retire_published()?;
        format!("Reconciled the unaccepted local checkpoint for `{item}` at `{commit}`.")
    };
    Ok(RecoveryReport::baseline_result(message, true))
}
