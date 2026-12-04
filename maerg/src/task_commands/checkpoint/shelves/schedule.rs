use crate::config::ProjectConfig;
use crate::task_commands::{
    ExecutionApproval, ProjectedRun, TaskRunMode, checked_execution_approval,
    continuous::{self, Pass},
    read_queue, require_green, verify_task_controlled,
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
        let store = |item: &str| {
            Store::at_target(
                context,
                lock,
                secret,
                (item, &definition, &approval.approval_digest),
                &target,
            )
        };
        let mut land = None;
        for (item, record) in &records {
            match &record.state {
                State::Landing { .. } => {
                    return Err(fail(format!(
                        "delivery task {item:?} has a retained landing; inspect and recover it before dispatch"
                    )));
                }
                State::Published { .. } => {
                    if let Some(phases) = groups.get(item) {
                        reject(
                            !completed(&queue, phases),
                            "published work cannot be reopened by detached scheduling",
                        )?;
                    }
                }
                State::Parked { .. } => {
                    let phases = groups.get(item).ok_or_else(|| fail(format!(
                        "delivery task {item:?} was removed from the queue with a retained shelf"
                    )))?;
                    if land.is_none()
                        && pass.item.is_none_or(|selected| selected == item)
                        && completed(&queue, phases)
                    {
                        land = Some(item.as_str());
                    }
                }
                _ => {
                    return Err(fail(format!(
                        "delivery task {item:?} has an unfinished private operation; recover it before dispatch"
                    )));
                }
            }
        }
        if let Some(item) = land {
            let store = store(item)?;
            ensure_base(&store, &records[item], &current, &queue, &groups[item])?;
            let committed = store.require_inputs(&current, &queue)?;
            store.require_completions(&records[item], &groups[item], &queue, &committed)?;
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
            let commit = store.finish_landing()?;
            store.retire_published()?;
            eprintln!("Local unaccepted detached checkpoint for `{item}`: {commit}");
            continue;
        }
        if !records
            .values()
            .any(|record| matches!(record.state, State::Parked { .. }))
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
            let store = store(item)?;
            let committed = store.require_inputs(&current, &queue)?;
            if !dispatch::released_dependencies(item, task, &queue, &committed)? {
                continue;
            }
            if let Some(record) = records.get(item.as_str()) {
                store.require_completions(record, phases, &queue, &committed)?;
                ensure_base(&store, record, &current, &queue, phases)?;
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

fn completed(queue: &TaskQueue, phases: &[String]) -> bool {
    phases.iter().all(|phase| {
        crate::task_commands::task_by_id(&queue.tasks, phase)
            .is_some_and(|task| task.status == TaskStatus::Completed)
    })
}

fn ensure_base(
    store: &Store<'_>,
    record: &Record,
    config: &ProjectConfig,
    queue: &TaskQueue,
    phases: &[String],
) -> Result<()> {
    if record.binding.base == store.binding.base {
        return store.require_binding(record);
    }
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
    reject(
        completed.iter().any(|task| task.kind.is_review()),
        "shelf needs reconciliation: completed review phases cannot be reused after target drift",
    )?;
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
    store.replay(&required, |source| {
        verify_replay(store, config, &completed, source)
    })
}

fn verify_replay(
    store: &Store<'_>,
    config: &ProjectConfig,
    tasks: &[&Task],
    source: TaskSource<'_>,
) -> Result<()> {
    if tasks.is_empty() {
        return Ok(());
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
    for task in tasks {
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
                }),
            },
            crate::task_commands::is_rust_verification(project),
            || store.require_anchor(),
        )?;
        require_green(config, &result)?;
    }
    Ok(())
}
