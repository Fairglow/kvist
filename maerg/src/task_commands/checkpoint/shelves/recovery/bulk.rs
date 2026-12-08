use crate::task_commands::{
    continuous::{item_groups, recovery::require_no_retained_run},
    current_queue_digest, ensure_task_attempt_recovered, retry_all, task_by_id,
};
use crate::task_queue::{TaskQueue, TaskStatus};

use super::*;

const COMMAND: &str = "kvist recover --all";
const OPERATION: &str = "bulk-shelf-recovery";

#[derive(Clone, Copy, PartialEq, Eq, Serialize)]
enum Action {
    Rebind,
    Reverify,
    Restart,
}

#[derive(Serialize)]
struct Step {
    component: PathBuf,
    item: String,
    action: Action,
    proof: String,
    description: String,
    interrupted: bool,
}

#[derive(Default, Serialize)]
struct Plan {
    queues: BTreeMap<PathBuf, String>,
    steps: Vec<Step>,
    skipped: Vec<String>,
}

pub(crate) fn recover_all_shelves(
    project_dir: &Path,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    let config = crate::config::load(project_dir)?;
    if !config.task_run.detached_shelves {
        return Err(fail(
            "project-wide shelf recovery requires the approved detached execution policy",
        ));
    }
    let plan = plan_project(project_dir, &config)?;
    let describe = |steps: &[Step]| {
        steps
            .iter()
            .map(|step| {
                format!(
                    "\n- {}: {}",
                    label(&step.component, &step.item),
                    step.description
                )
            })
            .collect::<String>()
    };
    let skipped = if plan.skipped.is_empty() {
        String::new()
    } else {
        format!("\n\n**Not changed:**\n\n{}", plan.skipped.join("\n\n"))
    };
    let token = digest(&encode(&(
        "kvist-project-shelf-recovery-v1",
        project_dir,
        &plan,
    ))?);
    if let Some(approval) = approval {
        reject(
            approval != token,
            "project-wide shelf recovery approval is stale; rerun `kvist recover --all`",
        )?;
        reject(
            plan.steps.is_empty(),
            "there are no approved shelf changes to apply",
        )?;
        let mut results = Vec::new();
        let mut failures = Vec::new();
        let mut fenced = BTreeSet::new();
        for step in &plan.steps {
            if fenced.contains(&step.component) {
                failures.push(format!(
                    "- {}: skipped after a failed recovery in this component.",
                    label(&step.component, &step.item)
                ));
                continue;
            }
            let result =
                validate_inspection_context(project_dir, &step.component).and_then(|context| {
                    with_recovery_lock(&context, OPERATION, COMMAND, Some(&step.proof), |apply| {
                        let Some((proof, lock)) = apply else {
                            return Err(fail(
                                "applying a bulk shelf action requires a component lock",
                            ));
                        };
                        apply_step(&context, step, proof, lock)
                    })
                });
            match result {
                Ok(result) => results.push(format!(
                    "- {}: {}",
                    label(&step.component, &step.item),
                    result.message
                )),
                Err(error) => {
                    fenced.insert(step.component.clone());
                    failures.push(format!(
                        "- {}: {}",
                        label(&step.component, &step.item),
                        crate::presentation::literal(&error.to_string())
                    ));
                }
            }
        }
        let message = format!(
            "{}{}{}\n\nNo task was started or accepted.",
            results.join("\n"),
            if failures.is_empty() {
                String::new()
            } else {
                format!(
                    "\n\n**Could not apply; inspect and preview again:**\n\n{}",
                    failures.join("\n")
                )
            },
            skipped,
        );
        return Ok(if failures.is_empty() {
            RecoveryReport::baseline_result(message, true)
        } else {
            RecoveryReport::partial(message)
        });
    }
    if plan.steps.is_empty() {
        return Ok(RecoveryReport::baseline_result(
            format!("No detached shelf changes can be applied.{skipped}"),
            false,
        ));
    }
    Ok(RecoveryReport::preview(
        format!(
            "**Nothing has changed.**{}
{skipped}\n\nRecovery starts no tasks. Preserved work is verified on a later run.",
            describe(&plan.steps)
        ),
        token,
        COMMAND,
    ))
}

fn plan_project(project: &Path, config: &ProjectConfig) -> Result<Plan> {
    let inspection = crate::project_state::inspect_artifacts(project)?;
    if inspection.state != crate::project_state::ProjectState::Current {
        return Err(fail(format!("project artifacts are {}", inspection.state)));
    }
    if let Some(error) = inspection.discovery_error {
        return Err(fail(format!(
            "cannot discover the project's components: {error}"
        )));
    }
    let mut components = inspection
        .components
        .into_iter()
        .map(|component| component.path)
        .collect::<BTreeSet<_>>();
    let converted = inspection.conversion.is_some_and(|conversion| {
        conversion.state == crate::conversion_state::ConversionState::Accepted
    });
    if converted {
        components.insert(PathBuf::from("."));
    }
    let (approval, _) = checked_execution_approval(project, config)?;
    let mut plan = Plan::default();
    for component in components {
        // Inventory first, so a component without shelves needs no recovery
        // lock or runnable queue.
        let context = TaskContext {
            component_dir: if component == Path::new(".") && converted {
                project.join(crate::conversion_state::CONVERSION_METADATA_DIRECTORY)
            } else {
                project.join(&config.component_root).join(&component)
            },
            project_dir: project.to_owned(),
            component_path: component.clone(),
        };
        let result = (|| -> Result<()> {
            let records = retained(&context)?;
            if unpublished(&records).is_empty() {
                return Ok(());
            }
            let context = validate_inspection_context(project, &component)?;
            let target = Target::attached(&context)?;
            let secret = load_existing_recovery_secret()?;
            let (queue, before) = read_queue_snapshot(&context.component_dir)?;
            let definition = definition_digest(&queue)?;
            with_recovery_lock(&context, OPERATION, COMMAND, None, |_| {
                require_available(&context)?;
                for (item, record) in &records {
                    if matches!(record.state, State::Published { .. }) {
                        continue;
                    }
                    let store = Store::at_target(
                        &context,
                        None,
                        &secret,
                        (item, &definition, &approval.approval_digest),
                        &target,
                        record.generation,
                    )?;
                    match choose(&store, record, config, &queue) {
                        Ok(Some((action, proof, description))) => plan.steps.push(Step {
                            component: component.clone(),
                            item: item.clone(),
                            action,
                            proof,
                            description,
                            interrupted: matches!(record.state, State::Restarting { .. }),
                        }),
                        Ok(None) => {}
                        Err(error) => plan.skipped.push(format!(
                            "- {}: {}",
                            label(&component, item),
                            crate::presentation::literal(&error.to_string())
                        )),
                    }
                }
                reject(
                    current_queue_digest(&context.component_dir)? != before
                        || head_branch(&context)? != (target.base.clone(), target.branch.clone()),
                    "queue or publishing target changed during recovery preview; retry",
                )?;
                Ok(RecoveryReport::baseline_result(String::new(), false))
            })?;
            plan.queues.insert(component.clone(), before);
            Ok(())
        })();
        if let Err(error) = result {
            plan.steps.retain(|step| step.component != component);
            plan.skipped.push(format!(
                "- `{}`: {}",
                decisions::component_argument(&component),
                crate::presentation::literal(&error.to_string())
            ));
        }
    }
    plan.steps.sort_by(|left, right| {
        (&left.component, !left.interrupted, &left.item).cmp(&(
            &right.component,
            !right.interrupted,
            &right.item,
        ))
    });
    Ok(plan)
}

fn require_available(context: &TaskContext) -> Result<()> {
    decisions::ensure_no_pending(&context.component_dir)?;
    retry_all::ensure_no_pending(&context.component_dir)?;
    require_no_retained_run(context)
}

fn choose(
    store: &Store<'_>,
    record: &Record,
    config: &ProjectConfig,
    queue: &TaskQueue,
) -> Result<Option<(Action, String, String)>> {
    reject(
        store.read()?.as_ref() != Some(record),
        "shelf changed during recovery preview",
    )?;
    reject(
        record.binding.branch != store.binding.branch,
        "shelf belongs to a different publishing branch",
    )?;
    reject(
        matches!(record.state, State::Landing { .. }),
        "a prepared landing requires individual finish or abort recovery",
    )?;
    let committed = store.require_inputs(config, queue)?;
    store.require_unpublished_phases(record, &committed)?;
    let phases = item_groups(&queue.tasks)?
        .remove(&store.binding.item)
        .ok_or_else(|| fail("the delivery item is no longer in the approved queue"))?;
    let fresh = matches!(record.state, State::Fresh);
    if fresh && store.require_fresh_binding(record).is_ok() {
        return Ok(None);
    }
    if let State::Parked { registration } = &record.state {
        if record.binding.base == store.binding.base && store.require_binding(record).is_ok() {
            // Validate even when there is nothing for this batch to do.
            let base = tree::entries(store.context, &record.binding.base)?;
            let pinned = tree::entries(store.context, &store.saved_tree(record)?)?;
            store.check_projection(registration, &record.binding.base, &base, &pinned)?;
            return Ok(None);
        }
        if store.approved_reconciliation(record)?
            || (record.binding.policy == store.binding.policy
                && record.binding.definition == store.binding.definition)
        {
            let (_, required) = schedule::replay_inputs(store, queue, &phases)?;
            if schedule::require_movable_handoff(store, record, queue)
                .and_then(|()| store.plan_replay(&required))
                .is_ok()
            {
                return Ok(None);
            }
        }
    }
    let preferred =
        if fresh || (matches!(record.state, State::Parked { .. }) && record.saved.is_none()) {
            Some(Action::Rebind)
        } else if matches!(record.state, State::Parked { .. }) {
            Some(Action::Reverify)
        } else {
            None
        };
    let mut incompatibility = None;
    if let Some(action) = preferred {
        match move_proof(store, record, queue, &committed, &phases, action) {
            Ok(proof) => {
                let description = if action == Action::Rebind {
                    "Rebind the verified-empty shelf under current approval without restarting phases."
                } else {
                    "Preserve the saved work and reverify it privately on the next eligible run, without rerunning completed authoring."
                };
                return Ok(Some((action, proof, description.into())));
            }
            Err(error) if fresh => return Err(error),
            Err(error) => incompatibility = Some(error),
        }
    }
    let report = store.restart(record, config, COMMAND, None, true, || {
        store.require_current_policy()
    })?;
    let proof = report
        .approval
        .ok_or_else(|| fail("shelf restart has no approval proof"))?;
    let description = incompatibility.map_or_else(
        || report.message.clone(),
        |error| {
            format!(
                "{}.\n\n{}",
                crate::presentation::literal(&error.to_string()),
                report.message
            )
        },
    );
    Ok(Some((Action::Restart, proof, description)))
}

fn move_proof(
    store: &Store<'_>,
    record: &Record,
    queue: &TaskQueue,
    committed: &TaskQueue,
    phases: &[String],
    action: Action,
) -> Result<String> {
    store.require_completions(record, phases, queue, committed)?;
    let old_tree = tree::entries(store.context, &record.binding.base)?;
    let affected = phases
        .iter()
        .map(|id| task_by_id(&queue.tasks, id).ok_or_else(|| fail("shelf phase is missing")))
        .collect::<Result<Vec<_>>>()?;
    let original = store.committed_queue(&old_tree)?;
    let published = original
        .tasks
        .iter()
        .chain(&committed.tasks)
        .filter(|task| {
            (phases.contains(&task.id) || task.public_id() == store.binding.item)
                && (task.status == TaskStatus::Completed || task.acceptance_id.is_some())
        });
    for task in published {
        reject(
            !phases.contains(&task.id)
                || task_by_id(&original.tasks, &task.id) != Some(task)
                || task_by_id(&queue.tasks, &task.id) != Some(task)
                || task_by_id(&committed.tasks, &task.id) != Some(task),
            "publication conflict: a previously published phase changed",
        )?;
    }
    let mut journals = Vec::new();
    for task in &affected {
        ensure_task_attempt_recovered(&store.context.component_dir, task, None)?;
        let path = existing_attempt_path(&store.context.component_dir, &task.id);
        journals.push(crate::task_commands::read_attempt_journal(&path)?.digest);
    }
    match action {
        Action::Rebind => {
            reject(
                record.saved.is_some()
                    || !record.completed.is_empty()
                    || !record.replay_verification.is_empty()
                    || affected.iter().any(|task| {
                        task.status != TaskStatus::Pending
                            && task_by_id(&original.tasks, &task.id) != Some(*task)
                    }),
                "shelf is not verified empty",
            )?;
            match &record.state {
                State::Fresh => reject(
                    path_metadata(&store.checkout_at(&record.binding.base))?.is_some(),
                    "fresh generation already has a private checkout",
                )?,
                State::Parked { registration } => store.check_projection(
                    registration,
                    &record.binding.base,
                    &old_tree,
                    &old_tree,
                )?,
                _ => {
                    return Err(fail(
                        "only a fresh or proven-pristine parked shelf can be rebound",
                    ));
                }
            }
        }
        Action::Reverify => {
            let (completed, required) = schedule::replay_inputs(store, queue, phases)?;
            schedule::replay_attempts(store, record, completed)?;
            schedule::require_movable_handoff(store, record, queue)?;
            store.plan_reconciliation(&required)?;
        }
        Action::Restart => return Err(fail("restart requires an exact reset plan")),
    }
    store.require_anchor()?;
    Ok(digest(&encode(&(
        "kvist-shelf-move-v1",
        action,
        &store.binding,
        record,
        &affected,
        journals,
    ))?))
}

fn apply_step(
    context: &TaskContext,
    step: &Step,
    proof: &str,
    lock: &TaskLock,
) -> Result<RecoveryReport> {
    require_available(context)?;
    let config = crate::config::load(&context.project_dir)?;
    let (approval, _) = checked_execution_approval(&context.project_dir, &config)?;
    reject(
        !config.task_run.detached_shelves,
        "detached execution approval changed",
    )?;
    let target = Target::attached(context)?;
    let secret = load_existing_recovery_secret()?;
    let (queue, before) = read_queue_snapshot(&context.component_dir)?;
    let definition = definition_digest(&queue)?;
    let records = target.scope.records(context, || Ok(secret.clone()))?;
    let record = records
        .get(&step.item)
        .ok_or_else(|| fail("approved shelf is missing"))?;
    let store = Store::at_target(
        context,
        Some(lock),
        &secret,
        (&step.item, &definition, &approval.approval_digest),
        &target,
        record.generation,
    )?;
    reject(
        record.binding.branch != store.binding.branch,
        "publishing branch changed",
    )?;
    if step.action == Action::Restart {
        return store.restart(record, &config, COMMAND, Some(proof), true, || {
            store.require_current_policy()
        });
    }
    let phases = item_groups(&queue.tasks)?
        .remove(&step.item)
        .ok_or_else(|| fail("approved delivery item no longer exists"))?;
    let committed = store.require_inputs(&config, &queue)?;
    reject(
        move_proof(&store, record, &queue, &committed, &phases, step.action)? != proof,
        "shelf recovery action changed; preview again",
    )?;
    let next = if step.action == Action::Rebind {
        Record {
            binding: store.binding.clone(),
            state: State::Fresh,
            reconciliation: None,
            generation: store.next_fresh_generation()?,
            ..record.clone()
        }
    } else {
        Record {
            reconciliation: Some(store.binding.clone()),
            ..record.clone()
        }
    };
    lock.revalidate()?;
    store.require_current_policy()?;
    store.require_anchor()?;
    reject(
        current_queue_digest(&context.component_dir)? != before,
        "queue changed during shelf recovery",
    )?;
    store.archive("reconcile", record)?;
    store.write(&next, record)?;
    Ok(RecoveryReport::baseline_result(
        if step.action == Action::Rebind {
            "Rebound the verified-empty shelf."
        } else {
            "Retained the shelf for fresh private verification on the next run."
        }
        .into(),
        true,
    ))
}

fn label(component: &Path, item: &str) -> String {
    format!("`{}` / `{item}`", decisions::component_argument(component))
}
