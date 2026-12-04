use crate::config::ProjectConfig;
use crate::task_commands::{
    ExecutionApproval, ProjectedRun, TaskRunMode, checked_execution_approval,
    continuous::{self, Pass},
    evidence_redactions, read_queue, redact_bounded, require_current_verification_scopes,
    require_green, task_role, verification_interrupted,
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
            !current.task_run.detached_shelves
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
        let records = target.scope.records(context, || Ok(secret.to_vec()))?;
        let unpublished = unpublished(&records);
        let store = |item: &str| {
            Store::at_target(
                context,
                Some(lock),
                secret,
                (item, &definition, &approval.approval_digest),
                &target,
                records.get(item).map_or(0, |record| record.generation),
            )
        };
        let mut land = Vec::new();
        for (item, record) in &records {
            match &record.state {
                State::Landing { .. } => {
                    return Err(fail(format!(
                        "delivery task {item:?} has a retained landing; inspect and recover it before dispatch"
                    )));
                }
                State::Published {
                    commit,
                    registration,
                } => {
                    if let Some(phases) = groups.get(item) {
                        store(item)?.require_publication(commit, &target.base)?;
                        reject(
                            !completed(&queue, phases),
                            "published work cannot be reopened by detached scheduling",
                        )?;
                    }
                    if record.binding.branch == target.branch {
                        let store = store(item)?;
                        if path_metadata(&store.checkout_at(&record.binding.base))?.is_some()
                            || path_metadata(&registration.admin)?.is_some()
                        {
                            store.retire_published()?;
                        }
                    }
                }
                State::Parked { .. } | State::Fresh => {
                    let phases = groups.get(item).ok_or_else(|| fail(format!(
                        "delivery task {item:?} was removed from the queue with a retained shelf"
                    )))?;
                    if matches!(record.state, State::Parked { .. })
                        && record.saved.is_some()
                        && pass.item.is_none_or(|selected| selected == item)
                        && completed(&queue, phases)
                    {
                        land.push(item.as_str());
                    }
                }
                _ => {
                    return Err(fail(format!(
                        "delivery task {item:?} has an unfinished private operation; recover it before dispatch"
                    )));
                }
            }
        }
        let mut needs_reconciliation = BTreeSet::new();
        for item in land {
            let store = store(item)?;
            let committed = store.require_inputs(&current, &queue)?;
            store.require_completions(&records[item], &groups[item], &queue, &committed)?;
            if !admit_replay(
                &store,
                &records[item],
                &current,
                &queue,
                &groups[item],
                &pass,
            )? {
                needs_reconciliation.insert(item);
                continue;
            }
            let queue_path = context.project_dir.join(store.queue_path());
            let before = tree::read_exact_marker(&queue_path, MAX_SCOPE_FILE_BYTES)?;
            reject(
                crate::task_queue::parse(&before).map_err(|error| fail(error.to_string()))?
                    != queue,
                "canonical queue changed before detached publication",
            )?;
            store.prepare_landing(super::landing::QueueUpdate {
                before: before.as_bytes(),
                live_after: before.as_bytes(),
            })?;
            let baseline = tree::entries(context, &store.binding.base)?;
            let commit = store.publish_landing(|| {
                let config = store.require_current_policy()?;
                store.require_controlled_inputs(&config, &queue, &baseline)
            })?;
            store.retire_published()?;
            eprintln!("Local unaccepted detached checkpoint for `{item}`: {commit}");
            continue 'dispatch;
        }
        if unpublished.is_empty()
            && queue
                .tasks
                .iter()
                .all(|task| task.status == TaskStatus::Completed)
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
            if pass
                .item
                .is_some_and(|selected| selected != task.public_id() && selected != item)
            {
                continue;
            }
            if needs_reconciliation.contains(item.as_str()) {
                continue;
            }
            let store = store(item)?;
            let committed = store.require_inputs(&current, &queue)?;
            if !dispatch::released_dependencies(item, task, &queue, &committed, &unpublished)? {
                continue;
            }
            if let Some(record) = records.get(item.as_str()) {
                store.require_completions(record, phases, &queue, &committed)?;
                if !admit_replay(&store, record, &current, &queue, phases, &pass)? {
                    continue;
                }
            } else {
                reject(
                    phases.iter().any(|id| {
                        crate::task_commands::task_by_id(&queue.tasks, id)
                            != crate::task_commands::task_by_id(&committed.tasks, id)
                    }),
                    "detached scheduling does not adopt retained shared-worktree phases",
                )?;
            }
            match store.execute_phase(
                &current,
                task,
                &queue,
                (pass.stream, pass.allow_control),
                &mut baseline_cache,
            )? {
                PhaseDisposition::Completed(output) | PhaseDisposition::Decision(output) => {
                    eprintln!("{output}")
                }
                PhaseDisposition::LocallyBlocked(error) => eprintln!("{error}"),
                PhaseDisposition::Deferred(error) => {
                    pass.deferred.insert(task.id.clone());
                    eprintln!("{error}");
                }
            }
            continue 'dispatch;
        }
        if pass.item.is_none() {
            pass.deferred.extend(
                crate::task_queue::current_phases(&queue.tasks)
                    .into_iter()
                    .filter(|task| crate::task_commands::task_is_ready(task, &queue.tasks))
                    .map(|task| task.id.clone()),
            );
        }
        if let Some(item) = pass.item {
            return Ok(format!(
                "Delivery task `{item}` has no eligible phase; inspect `kvist status`. No work was accepted."
            ));
        }
        return Ok(format!(
            "Component `{}` has no more eligible detached work; inspect `kvist status` for remaining tasks.",
            context.component_path.display()
        ));
    }
}

pub(super) fn completed(queue: &TaskQueue, phases: &[String]) -> bool {
    phases.iter().all(|phase| {
        crate::task_commands::task_by_id(&queue.tasks, phase)
            .is_some_and(|task| task.status == TaskStatus::Completed)
    })
}

fn admit_replay(
    store: &Store<'_>,
    record: &Record,
    config: &ProjectConfig,
    queue: &TaskQueue,
    phases: &[String],
    pass: &Pass<'_>,
) -> Result<bool> {
    match ensure_base(
        store,
        record,
        config,
        queue,
        phases,
        (pass.stream, pass.allow_control),
    ) {
        Ok(()) => Ok(true),
        Err(error @ KvistError::DetachedShelfNeedsReconciliation { .. }) if pass.item.is_none() => {
            eprintln!("{}: {error}", store.binding.item);
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

fn ensure_base(
    store: &Store<'_>,
    record: &Record,
    config: &ProjectConfig,
    queue: &TaskQueue,
    phases: &[String],
    controls: (bool, bool),
) -> Result<()> {
    if matches!(record.state, State::Fresh) {
        return store.require_fresh_binding(record);
    }
    if record.binding.base == store.binding.base {
        return store.require_binding(record);
    }
    let (completed, required) = replay_inputs(store, queue, phases)?;
    let completed = replay_attempts(store, record, completed)?;
    let old = store.projected_at(&record.binding.base);
    let parked_phase = record.saved.as_ref().map(|pin| &pin.phase);
    let paused = parked_phase
        .and_then(|phase| {
            crate::task_commands::task_by_id(&queue.tasks, &phase.task_id).map(|task| (phase, task))
        })
        .filter(|(_, task)| task.status == TaskStatus::Pending)
        .map(|(phase, task)| -> Result<_> {
            let pause = Pause::load(
                store.context,
                old.source(),
                queue,
                task,
                &store.binding.policy,
                store.secret,
            )?;
            if let Some(pause) = pause {
                reject(
                    pause.attempt_id != phase.attempt || pause.needs_finalization,
                    "verification pause does not belong to this shelf",
                )?;
                let before = JournalBoundary::at(&store.journal(phase)?);
                Ok(Some((task, phase, pause, before)))
            } else {
                Ok(None)
            }
        })
        .transpose()?
        .flatten();
    let baseline = tree::entries(store.context, &store.binding.base)?;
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
    store.replay(&required, |source| {
        let paused_task = paused
            .as_ref()
            .map(|(task, phase, _, _)| (*task, phase.attempt.as_str()));
        let tasks = completed
            .iter()
            .copied()
            .chain(paused_task)
            .collect::<Vec<_>>();
        let evidence = verify_replay(
            store,
            config,
            &tasks,
            source,
            controls,
            &require_current_inputs,
        )?;
        require_current_inputs()?;
        if let Some((_, phase, pause, before)) = paused {
            store.require_replay_journal(phase, &before)?;
            let scopes = evidence
                .last()
                .ok_or_else(|| fail("fresh verification evidence is missing"))?
                .source_scopes
                .clone();
            pause.bind_reverified_projection(store.context, store.lock()?, store.secret, scopes)?;
        }
        Ok(evidence)
    })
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
        .flat_map(|task| &task.required_read_paths)
        .map(|path| {
            Path::new(&store.binding.component)
                .join(path)
                .to_str()
                .map(str::to_owned)
                .ok_or_else(|| fail("required replay input is not UTF-8"))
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
    let probe = crate::sandbox::ensure_available(
        sandbox,
        project,
        config.vcs,
        &runner,
        &approval.backend(),
    )?;
    let mut verified = Vec::new();
    let redactions = evidence_redactions(config);
    for (task, attempt_id) in tasks {
        let scopes = verification_source_scopes(source)?;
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
                        stream: controls.0,
                        allow_control: controls.1,
                        reverified: &verified,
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
            TaskRunMode::Continuous {
                projected: Some(ProjectedRun {
                    source,
                    expected_policy: &store.binding.policy,
                    attempt: None,
                    reverified: &[],
                }),
            },
            crate::task_commands::is_rust_verification(project),
            || store.require_anchor(),
        );
        if verification_interrupted(&result) || sav::take_interrupted() {
            return Err(cancelled_replay(store));
        }
        let result = result?;
        require_green(config, &result)?;
        require_current_verification_scopes(source, &scopes)?;
        verified.push(ReplayVerification {
            task_id: task.id.clone(),
            attempt_id: (*attempt_id).to_owned(),
            command: redact_bounded(result.command, &redactions, 4096),
            source_scopes: scopes,
            review_digest,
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
            "review {:?} did not finish cleanly on the replay candidate; inspect its retained evidence before restarting",
            task.id
        ),
    )?;
    store.replay_review_digest(&task.id, attempt_id, &store.binding.base)
}

fn cancelled_replay(store: &Store<'_>) -> KvistError {
    KvistError::TaskRunCancelled {
        task_id: store.binding.item.clone(),
        reason: "Private replay verification was interrupted; the original shelf and candidate were retained.".into(),
    }
}
