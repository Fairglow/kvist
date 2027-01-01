use crate::config::ProjectConfig;
use crate::task_commands::{
    ExecutionApproval, ProjectedRun, TaskRunMode, checked_execution_approval,
    continuous::{self, Pass},
    contract_gate, evidence_redactions, read_queue, redact_bounded,
    require_current_verification_scopes, require_green, run_reporting, task_role,
    verification_interrupted,
    verification_pause::Pause,
    verification_source_scopes, verify_task_controlled,
};
use crate::task_queue::{Task, TaskQueue, TaskStatus};

use super::{dispatch::PhaseDisposition, *};

pub(in crate::task_commands) fn run(
    context: &TaskContext,
    approval: &ExecutionApproval,
    secret: &[u8],
    lock: &TaskLock,
    pass: Pass<'_>,
) -> Result<String> {
    let mut baseline_cache = crate::sandbox::RustBaselineCache::default();
    let mut reported_deferrals = BTreeSet::new();
    let mut discarded = BTreeSet::new();
    // Public ID of the first task actually executed in this pass, used to
    // stop after its remaining phases finish.
    let mut first_executed: Option<String> = None;
    let definition = continuous::definition_digest(&read_queue(&context.component_dir)?)?;
    'dispatch: loop {
        lock.revalidate()?;
        if sav::take_interrupted() {
            return Err(KvistError::TaskRunCancelled {
                task_id: pass.item.unwrap_or("component").to_owned(),
                reason: "Interrupted between detached phases; no phase was replayed.".into(),
            });
        }
        let current = crate::config::load(&context.project_dir)?;
        let (current_approval, _) = checked_execution_approval(&context.project_dir, &current)?;
        reject(
            !current.task_run.uses_detached()
                || current_approval.approval_digest != approval.approval_digest,
            "execution approval changed while scheduling private tasks",
        )?;
        let queue = read_queue(&context.component_dir)?;
        reject(
            continuous::definition_digest(&queue)? != definition,
            "task definitions changed while scheduling detached work",
        )?;
        let groups = continuous::item_groups(&queue.tasks)?;
        let target = Target::attached(context)?;
        let new_store = |item: &str, generation| {
            Store::at_target(
                context,
                Some(lock),
                secret,
                (item, &definition, &approval.approval_digest),
                &target,
                generation,
            )
        };
        let mut records = BTreeMap::new();
        for (item, phases) in &groups {
            let store = new_store(item, 0)?;
            let (record, changed) = automatic::active(&store, phases, true, &queue)?;
            if let Some(record) = record {
                records.insert(item.as_str(), record);
            }
            if changed
                && (head_branch(context)? != (target.base.clone(), target.branch.clone())
                    || read_queue(&context.component_dir)? != queue)
            {
                continue 'dispatch;
            }
        }
        crate::task_commands::guard_known_attempt_journals(&context.component_dir, &queue)?;
        crate::task_commands::ensure_component_attempts_recovered_except(
            &context.component_dir,
            &queue,
            None,
        )?;
        if current.task_run.require_clean_checkout {
            require_clean_checkout(context)?;
        }
        let store = |item: &str| {
            new_store(
                item,
                records.get(item).map_or(0, |record| record.generation),
            )
        };
        if let Some(item) = groups.keys().next() {
            let store = store(item)?;
            if let Some(metadata) = store.metadata_checkpoint(&current, &queue)? {
                let commit = store
                    .publish_metadata(metadata, &queue)
                    .map_err(|error| stopped_operation(item, error))?;
                blad::diagnostic!("Local checkpoint of accepted queue metadata: {commit}");
                continue 'dispatch;
            }
        }
        for (&item, record) in &records {
            if !matches!(record.state, State::Parked { .. })
                || !completed(&queue, &groups[item])
                || !pass.admits_id(item)
                || groups[item].iter().any(|id| pass.deferred.contains(id))
            {
                continue;
            }
            let store = store(item)?;
            let committed = store.require_inputs(&current, &queue)?;
            match admit_replay(
                &store,
                record,
                &current,
                &queue,
                &groups[item],
                &committed,
                (&pass, None),
            ) {
                Ok(false) => {}
                Ok(true) => continue 'dispatch,
                Err(error @ KvistError::TaskRunCancelled { .. }) => return Err(error),
                Err(error) => {
                    if head_branch(context)? == (target.base.clone(), target.branch.clone()) {
                        discard_for_pass(
                            &store,
                            &groups[item],
                            &mut discarded,
                            pass.deferred,
                            error,
                        )?;
                    }
                    continue 'dispatch;
                }
            }
            let queue_path = context.project_dir.join(store.queue_path());
            let before = tree::read_exact_marker(&queue_path, MAX_SCOPE_FILE_BYTES)?;
            reject(
                crate::task_queue::parse(&before).map_err(|error| fail(error.to_string()))?
                    != queue,
                "canonical queue changed before detached publication",
            )?;
            let commit = (|| {
                store.prepare_landing(super::landing::QueueUpdate {
                    before: before.as_bytes(),
                    live_after: before.as_bytes(),
                })?;
                let baseline = tree::entries(context, &store.binding.base)?;
                store.publish_landing(|| {
                    let config = store.require_current_policy()?;
                    store.require_controlled_inputs(&config, &queue, &baseline)
                })
            })();
            match commit {
                Ok(commit) => {
                    blad::diagnostic!("Local unaccepted checkpoint for `{item}`: {commit}")
                }
                Err(error) => {
                    if let Ok(Some(record)) = store.discover()
                        && matches!(record.state, State::Landing { .. })
                        && store.reconcile_landing(&record, true, &queue)?
                    {
                        store.retire_landing(&record)?;
                        continue 'dispatch;
                    }
                    if head_branch(context)? == (target.base.clone(), target.branch.clone()) {
                        discard_for_pass(
                            &store,
                            &groups[item],
                            &mut discarded,
                            pass.deferred,
                            error,
                        )?;
                    }
                    continue 'dispatch;
                }
            }
            if current.task_run.require_clean_checkout {
                pass.deferred.baseline_moved();
                reported_deferrals.clear();
            }
            continue 'dispatch;
        }
        if queue
            .tasks
            .iter()
            .all(|task| task.status == TaskStatus::Completed)
            && !automatic::unpublished_completion(context, &queue, None)?
        {
            super::super::super::continuous::record_final_state(context, &queue, &current)?;
            return Ok(format!(
                "Component `{}` is awaiting human approval; no work was accepted automatically.",
                context.component_path.display()
            ));
        }

        for task in crate::task_queue::current_phases(&queue.tasks) {
            if !crate::task_commands::task_is_ready(task, &queue.tasks)
                || pass.deferred.contains(&task.id)
            {
                continue;
            }
            let (item, phases) = groups
                .iter()
                .find(|(_, phases)| phases.contains(&task.id))
                .ok_or_else(|| fail("ready phase has no delivery group"))?;
            if !pass.admits(task) && !pass.admits_id(item) {
                continue;
            }
            let store = store(item)?;
            let committed = store.require_inputs(&current, &queue)?;
            if let Some(dependency) =
                dispatch::unpublished_dependency(item, task, &queue, &committed)?
            {
                if reported_deferrals.insert(task.id.clone()) {
                    run_reporting::phase(
                        context,
                        task,
                        "pending (deferred)",
                        &format!(
                            "Waiting for delivery `{}` to checkpoint; completed private phases are not yet public.",
                            dependency.public_id()
                        ),
                    );
                }
                continue;
            }
            let correction = contract_gate::detached_correction(
                context,
                task,
                || Ok(secret.to_vec()),
                || super::replay::committed_contract_suite(context, &target.base),
            )?;
            if correction.is_some() && !pass.is_selective() {
                pass.deferred.extend([task.id.clone()]);
                blad::diagnostic!("{}", contract_gate::detached_guidance(context, task));
                continue;
            }
            if let Some(record) = records.get(item.as_str()) {
                match admit_replay(
                    &store,
                    record,
                    &current,
                    &queue,
                    phases,
                    &committed,
                    (&pass, correction.as_ref().map(|_| task.id.as_str())),
                ) {
                    Ok(false) => {}
                    Ok(true) => continue 'dispatch,
                    Err(error @ KvistError::TaskRunCancelled { .. }) => return Err(error),
                    Err(error) if correction.is_some() => {
                        pass.deferred.extend([task.id.clone()]);
                        blad::diagnostic!(
                            "Contract fixture retry for `{}` could not reconcile the retained work: {error}",
                            task.public_id()
                        );
                        continue;
                    }
                    Err(error) => {
                        discard_for_pass(&store, phases, &mut discarded, pass.deferred, error)?;
                        continue 'dispatch;
                    }
                }
            } else {
                reject(
                    phases.iter().any(|id| {
                        let live = crate::task_commands::task_by_id(&queue.tasks, id);
                        live.is_some_and(|task| task.status == TaskStatus::Completed)
                            && live != crate::task_commands::task_by_id(&committed.tasks, id)
                    }),
                    "detached scheduling does not adopt retained shared-worktree phases",
                )?;
            }
            let store = if records.contains_key(item.as_str()) {
                store
            } else {
                store.with_fresh_generation()?
            };
            let outcome = store
                .execute_phase(
                    &current,
                    task,
                    &queue,
                    (pass.stream, pass.allow_control, correction.as_ref()),
                    &mut baseline_cache,
                )
                .map_err(|error| stopped_operation(task.public_id(), error))?;
            let next = if pass.is_selective() {
                "No later phase of the selected task will run."
            } else {
                "Continuing with independent ready work."
            };
            first_executed.get_or_insert_with(|| task.public_id().to_owned());
            match outcome {
                PhaseDisposition::Completed(output) => {
                    blad::diagnostic!("{output}");
                    run_reporting::phase(
                        context,
                        task,
                        "phase completed",
                        "Awaiting completion of the delivery task.",
                    );
                }
                PhaseDisposition::Decision(output) => {
                    blad::diagnostic!("{output}");
                    run_reporting::phase(context, task, "awaiting decision", next);
                }
                PhaseDisposition::LocallyBlocked(error) => {
                    blad::diagnostic!("{error}");
                    run_reporting::phase(context, task, "blocked", next);
                }
                PhaseDisposition::PreflightDeferred(error) => {
                    pass.deferred.after_outcome(task.id.clone(), &error);
                    if current.task_run.require_clean_checkout
                        && let KvistError::TaskDeferred { reason, .. } = &error
                    {
                        if reported_deferrals.insert(reason.clone()) {
                            blad::diagnostic!("Dispatch deferred before model inference: {reason}");
                        }
                    } else {
                        blad::diagnostic!("{error}");
                    }
                    run_reporting::phase(context, task, "pending (deferred)", next);
                }
                PhaseDisposition::AttemptDeferred(error) => {
                    let next = if pass.deferred.after_outcome(task.id.clone(), &error) {
                        "Requesting architect guidance before retrying this phase."
                    } else {
                        next
                    };
                    blad::diagnostic!("{error}");
                    run_reporting::phase(context, task, "pending (attempt deferred)", next);
                }
                PhaseDisposition::ProjectionLost(error) => {
                    discard_for_pass(&store, phases, &mut discarded, pass.deferred, error)?;
                }
            }
            let first_group_done = first_executed
                .as_deref()
                .is_some_and(|first| groups.get(first).is_some_and(|ids| completed(&queue, ids)));
            if pass.stop_after_one && first_group_done {
                return Ok(format!(
                    "Stopped after one task (`{}`) in component `{}`; no further task was started. Rerun `kvist task run` to continue.",
                    first_executed.as_deref().unwrap_or(task.public_id()),
                    context.component_path.display()
                ));
            }
            continue 'dispatch;
        }
        if !pass.is_selective() {
            pass.deferred.extend(
                crate::task_queue::current_phases(&queue.tasks)
                    .into_iter()
                    .filter(|task| crate::task_commands::task_is_ready(task, &queue.tasks))
                    .map(|task| task.id.clone()),
            );
        }
        if pass.items.is_some() {
            // Multi-task selection exhausted: report what remains of the
            // selection without admitting anything else.
            let component =
                crate::task_commands::decisions::component_argument(&context.component_path);
            let remaining = crate::task_queue::current_phases(&queue.tasks)
                .into_iter()
                .filter(|task| pass.admits(task) && task.status != TaskStatus::Completed)
                .map(|task| {
                    format!(
                        "{} ({})",
                        task.public_id(),
                        crate::task_commands::status_name(task.status)
                    )
                })
                .collect::<Vec<_>>();
            if remaining.is_empty() {
                return Ok(format!(
                    "Selected tasks in component `{}` are complete; no work was accepted automatically.",
                    context.component_path.display()
                ));
            }
            return Ok(format!(
                "No more eligible phases for the selected tasks in component `{}`. Remaining:\n{}\nInspect `kvist status {component}`.",
                context.component_path.display(),
                remaining.join("\n")
            ));
        }
        if let Some(item) = pass.item {
            let component =
                crate::task_commands::decisions::component_argument(&context.component_path);
            if let Some(task) = crate::task_queue::current_phase(&queue.tasks, item) {
                let state = crate::task_queue::visible_status(
                    task,
                    crate::task_commands::status_name(task.status),
                );
                if task.status == TaskStatus::Completed
                    && !automatic::unpublished_completion(context, &queue, Some(item))?
                {
                    return Ok(format!(
                        "Delivery task `{item}` completed; no work was accepted automatically."
                    ));
                }
                if task.status == TaskStatus::Completed {
                    return Err(stopped_operation(
                        item,
                        fail("completed phases were not checkpointed"),
                    ));
                }
                return Ok(format!(
                    "Delivery task `{item}` is {state}; no eligible phase remains in this run. Inspect `kvist status {component}`."
                ));
            }
            if automatic::unpublished_completion(context, &queue, None)? {
                return Err(stopped_operation(
                    "component",
                    fail("completed phases were not checkpointed"),
                ));
            }
            return Ok(format!(
                "Delivery task `{item}` has no eligible phase; inspect `kvist status {component}`. No work was accepted."
            ));
        }
        return Ok(format!(
            "Component `{}` has no more eligible work; inspect `kvist status` for remaining tasks.",
            context.component_path.display()
        ));
    }
}

fn stopped_operation(task_id: &str, error: KvistError) -> KvistError {
    match error {
        error if continuous::is_component_fence(&error) => error,
        KvistError::TaskRunCancelled { .. } | KvistError::TaskRunFailed { .. } => error,
        _ => KvistError::TaskRunFailed {
            task_id: task_id.to_owned(),
            reason: error.to_string(),
        },
    }
}

pub(super) fn completed(queue: &TaskQueue, phases: &[String]) -> bool {
    phases.iter().all(|phase| {
        crate::task_commands::task_by_id(&queue.tasks, phase)
            .is_some_and(|task| task.status == TaskStatus::Completed)
    })
}

fn discard_for_pass(
    store: &Store<'_>,
    phases: &[String],
    discarded: &mut BTreeSet<String>,
    deferred: &mut continuous::DeferredTasks,
    error: KvistError,
) -> Result<()> {
    // A shelf is an optimisation, never a gate: a shelf that cannot
    // be replayed or landed is discarded and the item restarts
    // cleanly from the committed base. `discard` resets the
    // unpublished phases to `pending` and removes the projection,
    // so the next sweep starts fresh instead of retrying the same
    // unusable snapshot. Only when the item has already been
    // discarded once in this pass *and* still cannot proceed (the
    // failure is no longer the shelf's) do we defer it, so a
    // genuinely failing restart cannot loop forever.
    tracing::debug!(%error, task = %store.binding.item, "discarding unusable private work");
    let record = store.discover().unwrap_or_else(|error| {
        tracing::debug!(%error, "ignoring an invalid private snapshot");
        None
    });
    let already_discarded = !discarded.insert(store.binding.item.clone());
    store.discard(record.as_ref(), phases)?;
    if already_discarded {
        blad::diagnostic!(
            "Shelf for `{}` was discarded and the clean restart still failed: {error}. Deferring until the next run.",
            store.binding.item
        );
        deferred.extend(phases.iter().cloned());
    } else {
        blad::diagnostic!(
            "Discarded unusable shelf for `{}`; restarting cleanly from the committed base.",
            store.binding.item
        );
    }
    Ok(())
}

fn admit_replay(
    store: &Store<'_>,
    record: &Record,
    config: &ProjectConfig,
    queue: &TaskQueue,
    phases: &[String],
    committed: &TaskQueue,
    (pass, fixture_task): (&Pass<'_>, Option<&str>),
) -> Result<bool> {
    store
        .require_completions(record, phases, queue, committed)
        .and_then(|()| {
            ensure_base(
                store,
                record,
                config,
                queue,
                phases,
                (pass.stream, pass.allow_control, fixture_task),
            )
        })
}

fn ensure_base(
    store: &Store<'_>,
    record: &Record,
    config: &ProjectConfig,
    queue: &TaskQueue,
    phases: &[String],
    (stream, allow_control, fixture_task): (bool, bool, Option<&str>),
) -> Result<bool> {
    if matches!(record.state, State::Fresh) {
        return store.require_fresh_binding(record).map(|()| false);
    }
    if record.binding.base == store.binding.base {
        return store.require_binding(record).map(|()| false);
    }
    require_movable_handoff(store, record, queue)?;
    let (completed, required) = replay_inputs(store, queue, phases)?;
    let completed = replay_attempts(store, record, completed)?;
    let baseline = tree::entries(store.context, &store.binding.base)?;
    let review_target = &store.binding.base;
    let require_current_inputs = || {
        store.require_anchor()?;
        let config = store.require_current_policy()?;
        reject(
            read_queue(&store.context.component_dir)? != *queue,
            "canonical queue changed during private replay",
        )?;
        store.require_controlled_inputs(&config, queue, &baseline)?;
        Ok(config)
    };
    store.replay(&required, fixture_task, |source| {
        let boundaries = completed
            .iter()
            .map(|(task, attempt)| {
                let phase = Phase {
                    task_id: task.id.clone(),
                    kind: task.kind,
                    attempt: (*attempt).to_owned(),
                };
                let before = JournalBoundary::at(&store.journal(&phase)?);
                Ok((phase, before))
            })
            .collect::<Result<Vec<_>>>()?;
        let evidence = verify_replay(
            store,
            config,
            &completed,
            source,
            (stream, allow_control),
            review_target,
            &require_current_inputs,
        )?;
        require_current_inputs()?;
        for (phase, before) in boundaries {
            reject(
                !before.suffix(&store.journal(&phase)?)?.is_empty(),
                "the retained attempt journal changed during replay",
            )?;
        }
        Ok(evidence)
    })?;
    Ok(true)
}

pub(super) fn require_movable_handoff(
    store: &Store<'_>,
    record: &Record,
    queue: &TaskQueue,
) -> Result<()> {
    if let Some(pin) = &record.saved
        && let Some(task) = crate::task_commands::task_by_id(&queue.tasks, &pin.phase.task_id)
        && task.status == TaskStatus::Pending
    {
        require_reconciliation(
            Pause::outstanding(store.context, task)?,
            "a retained verification handoff cannot move to another baseline",
        )?;
    }
    Ok(())
}

pub(super) fn replay_attempts<'task, 'record>(
    store: &Store<'_>,
    record: &'record Record,
    completed: Vec<&'task Task>,
) -> Result<Vec<(&'task Task, &'record str)>> {
    let original = store.committed_queue(&tree::entries(store.context, &record.binding.base)?)?;
    let mut attempts = Vec::new();
    for task in completed {
        if let Some(done) = record.completed.get(&task.id) {
            attempts.push((task, done.phase.attempt.as_str()));
        } else {
            require_reconciliation(
                crate::task_commands::task_by_id(&original.tasks, &task.id) != Some(task),
                format!(
                    "phase {:?} has neither private completion evidence nor an unchanged committed disposition",
                    task.id
                ),
            )?;
        }
    }
    Ok(attempts)
}

pub(super) fn replay_inputs<'a>(
    store: &Store<'_>,
    queue: &'a TaskQueue,
    phases: &[String],
) -> Result<(Vec<&'a Task>, BTreeSet<String>)> {
    let tasks = phases
        .iter()
        .map(|id| {
            crate::task_commands::task_by_id(&queue.tasks, id)
                .ok_or_else(|| fail("replay phase disappeared from the queue"))
        })
        .collect::<Result<Vec<_>>>()?;
    let completed = tasks
        .iter()
        .copied()
        .filter(|task| task.status == TaskStatus::Completed)
        .collect::<Vec<_>>();
    let required = tasks
        .iter()
        .flat_map(|task| {
            task.required_read_paths
                .iter()
                .map(move |path| (task, path))
        })
        .map(|(task, path)| {
            let component = Path::new(&store.binding.component);
            let path = Path::new(path);
            let resolved = if task.kind == crate::task_queue::TaskKind::ContractTest
                && let Ok(relative) = path.strip_prefix("tests")
            {
                crate::contract_tests::relative(component)?
                    .ok_or_else(|| fail("no external suite for required replay input"))?
                    .join(relative)
            } else {
                component.join(path)
            };
            resolved
                .into_os_string()
                .into_string()
                .map_err(|_| fail("required replay input is not UTF-8"))
        })
        .collect::<Result<BTreeSet<_>>>()?;
    Ok((completed, required))
}

fn verify_replay(
    store: &Store<'_>,
    config: &ProjectConfig,
    tasks: &[(&Task, &str)],
    source: TaskSource<'_>,
    controls: (bool, bool),
    review_target: &str,
    require_current_inputs: &impl Fn() -> Result<ProjectConfig>,
) -> Result<Vec<ReplayVerification>> {
    if tasks.is_empty() {
        return Ok(Vec::new());
    }
    let project = &store.binding.project;
    let (approval, runner) = checked_execution_approval(project, config)?;
    reject(
        approval.approval_digest != store.binding.policy,
        "execution approval changed before replay verification",
    )?;
    let sandbox = config
        .sandbox
        .as_ref()
        .ok_or_else(|| fail("sandbox is not configured for replay verification"))?;
    let backend = approval.backend();
    let probe = crate::sandbox::ensure_available(sandbox, project, config.vcs, &runner, &backend)?;
    let mut verified = Vec::new();
    let redactions = evidence_redactions(config);
    for (task, attempt_id) in tasks {
        let scopes = verification_source_scopes(source)?;
        let mode = TaskRunMode::Continuous {
            projected: Some(ProjectedRun {
                source,
                expected_policy: &store.binding.policy,
                attempt: None,
                reverified: &[],
                contract_correction: None,
            }),
        };
        let review_digest = task
            .kind
            .is_review()
            .then(|| {
                refresh_review(
                    store,
                    source,
                    &require_current_inputs()?,
                    task,
                    continuous::ReviewOptions {
                        attempt_id,
                        replay_target: Some(&store.binding.base),
                        replay_artifact: Some(review_target),
                        stream: controls.0,
                        allow_control: controls.1,
                        reverified: &verified,
                        mode,
                        probe: &probe,
                        policy_identity: &store.binding.policy,
                    },
                )
            })
            .transpose()?;
        let result = verify_task_controlled(
            &store.context.component_path,
            task,
            project,
            config,
            &probe,
            &store.binding.policy,
            &mut crate::sandbox::CargoParallelism::Normal,
            None,
            mode,
            false,
            crate::task_commands::is_rust_verification(project),
            || store.require_anchor(),
        );
        if verification_interrupted(&result) || sav::take_interrupted() {
            return Err(cancelled_replay(store));
        }
        let result = result?;
        require_green(config, &result)?;
        require_current_verification_scopes(source, &scopes)?;
        let named_contract_log = (task.kind == TaskKind::ContractTest)
            .then(|| {
                crate::task_commands::verification_log::retain_named_contract(
                    store.context,
                    &task.id,
                    &result,
                )
            })
            .transpose()?;
        verified.push(ReplayVerification {
            task_id: task.id.clone(),
            attempt_id: (*attempt_id).to_owned(),
            command: redact_bounded(result.command, &redactions, 4096),
            source_scopes: scopes,
            named_contract_log,
            review_digest,
            review_target: (review_target != store.binding.base).then(|| review_target.to_owned()),
        });
    }
    Ok(verified)
}

fn refresh_review(
    store: &Store<'_>,
    source: TaskSource<'_>,
    config: &ProjectConfig,
    task: &Task,
    options: continuous::ReviewOptions<'_>,
) -> Result<String> {
    let role = task_role(task.kind);
    let attempt_id = options.attempt_id;
    let replay_target = options.replay_artifact.or(options.replay_target);
    let result = continuous::execute_review(
        store.context,
        source,
        config,
        task,
        &config.agent.execution_role(role),
        role,
        options,
    );
    if matches!(result, Err(KvistError::ReviewCancelled { .. })) || sav::take_interrupted() {
        return Err(cancelled_replay(store));
    }
    reject(
        !result?.success,
        &format!(
            "review {:?} did not finish cleanly on the replay candidate",
            task.id
        ),
    )?;
    store.replay_review_digest(
        &task.id,
        attempt_id,
        replay_target.unwrap_or(&store.binding.base),
    )
}

fn cancelled_replay(store: &Store<'_>) -> KvistError {
    KvistError::TaskRunCancelled {
        task_id: store.binding.item.clone(),
        reason: "Interrupted during verification; no later phase was started.".into(),
    }
}
