use crate::config::ProjectConfig;
use crate::task_commands::{
    ProjectedRun, RunResources, TaskRunMode, checked_execution_approval, continuous,
    contract_gate::DetachedCorrection, ensure_component_attempts_recovered_except, next_attempt_id,
    read_queue, run_task_under_lock, task_by_id, task_is_ready, verification_pause::Pause,
};
use crate::task_queue::{Task, TaskQueue, TaskStatus};

use super::*;

#[derive(Debug)]
pub(super) enum PhaseDisposition {
    Completed(String),
    Decision(String),
    LocallyBlocked(KvistError),
    PreflightDeferred(KvistError),
    AttemptDeferred(KvistError),
    ProjectionLost(KvistError),
}

impl Store<'_> {
    pub(super) fn require_inputs(
        &self,
        config: &ProjectConfig,
        live: &TaskQueue,
    ) -> Result<TaskQueue> {
        self.require_anchor()?;
        let inventory = tree::entries(self.context, &self.binding.base)?;
        let committed = self.committed_queue(&inventory)?;
        queue::compatible_queue(&committed, live, &self.binding.definition)?;
        self.require_controlled_inputs(config, live, &inventory)?;
        self.require_anchor()?;
        Ok(committed)
    }

    pub(super) fn require_current_policy(&self) -> Result<ProjectConfig> {
        let current = crate::config::load(&self.binding.project)?;
        let (approval, _) = checked_execution_approval(&self.binding.project, &current)?;
        reject(
            !current.task_run.uses_detached() || approval.approval_digest != self.binding.policy,
            "detached execution approval changed",
        )?;
        Ok(current)
    }

    pub(super) fn require_controlled_inputs(
        &self,
        config: &ProjectConfig,
        live: &TaskQueue,
        inventory: &tree::Tree,
    ) -> Result<()> {
        let mut paths = vec![self.binding.project.join("ROOT_CONTRACT.md")];
        paths.extend(
            ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md"]
                .map(|name| self.context.component_dir.join(name)),
        );
        if live.component.parent_contract.is_some() {
            let (parent, _) = crate::discovery::find_parent_component_dir(
                &self.binding.project.join(&config.component_root),
                &self.context.component_path,
            )?;
            paths.push(parent.join("CONTRACT.md"));
        }
        for path in paths {
            let relative = path
                .strip_prefix(&self.binding.project)
                .map_err(|_| fail("controlled input is outside the committed project"))?
                .components()
                .collect::<PathBuf>();
            let relative = relative
                .to_str()
                .filter(|path| tree::valid_path(path))
                .ok_or_else(|| fail("controlled input is not a valid Git path"))?;
            let entry = inventory
                .get(relative)
                .filter(|entry| entry.size <= MAX_SCOPE_FILE_BYTES)
                .ok_or_else(|| fail(format!("required input is not committed at {relative:?}")))?;
            let expected = git(
                self.context,
                None,
                &["cat-file", "blob", &entry.oid],
                &[],
                MAX_SCOPE_FILE_BYTES,
            )?;
            let (state, actual) =
                tree::image(&self.binding.project, relative, MAX_SCOPE_FILE_BYTES)?;
            reject(
                state.mode != entry.mode || actual != expected,
                &format!("required input {relative:?} differs from the detached baseline"),
            )?;
        }
        Ok(())
    }

    pub(super) fn execute_phase(
        &self,
        config: &ProjectConfig,
        task: &Task,
        queue: &TaskQueue,
        (stream, allow_control, contract_correction): (bool, bool, Option<&DetachedCorrection>),
        baseline_cache: &mut crate::sandbox::RustBaselineCache,
    ) -> Result<PhaseDisposition> {
        let lock = self.lock()?;
        reject(
            read_queue(&self.context.component_dir)? != *queue,
            "canonical queue changed before detached phase admission",
        )?;
        let committed = self.require_inputs(config, queue)?;
        reject(
            !released_dependencies(&self.binding.item, task, queue, &committed)?,
            "task phase is not ready or a dependency has not published",
        )?;
        let projected = self.projected_context();
        let shelf = match self.read() {
            Ok(shelf) => shelf,
            Err(error) => return Ok(PhaseDisposition::ProjectionLost(error)),
        };
        let reverified = shelf
            .as_ref()
            .map_or(&[][..], |record| record.replay_verification.as_slice());
        let pause = match Pause::load(
            self.context,
            projected.source(),
            queue,
            task,
            &self.binding.policy,
            self.secret,
        ) {
            Ok(pause) => pause,
            Err(error) if shelf.is_some() => return Ok(PhaseDisposition::ProjectionLost(error)),
            Err(error) => return Err(error),
        };
        let retained = if let Some(pause) = &pause {
            reject(
                pause.pause.needs_finalization,
                "detached scheduling cannot adopt a standalone verification",
            )?;
            let record = shelf.clone().ok_or_else(|| {
                fail("detached scheduling cannot adopt a shared verification handoff")
            })?;
            self.require_binding(&record)?;
            Some(record)
        } else {
            None
        };
        let phase = Phase {
            task_id: task.id.clone(),
            kind: task.kind,
            attempt: match &pause {
                Some(resume) => resume.pause.attempt_id.clone(),
                None => next_attempt_id(&self.context.component_dir, task, &queue.tasks)?,
            },
        };
        let before = self.journal(&phase)?;
        let projection = match self.start_phase(phase.clone(), pause.is_some()) {
            Ok(projection) => projection,
            Err(error) => return Ok(PhaseDisposition::ProjectionLost(error)),
        };
        let mut revisions = BTreeMap::new();
        let outcome = run_task_under_lock(
            &self.context.project_dir,
            &self.context.component_path,
            (&task.id, task.public_id()),
            (stream, allow_control),
            TaskRunMode::Continuous {
                projected: Some(ProjectedRun {
                    source: projection.source(),
                    expected_policy: &self.binding.policy,
                    attempt: Some((&phase.attempt, pause.is_some())),
                    reverified,
                    contract_correction,
                }),
            },
            Some(lock),
            RunResources {
                baseline_cache,
                projected_revisions: Some(&mut revisions),
            },
        );
        let after = read_queue(&self.context.component_dir)?;
        let executed = task_by_id(&after.tasks, &task.id)
            .ok_or_else(|| fail("executed detached task disappeared from the queue"))?;
        let disposition = match (outcome, executed.status) {
            (Ok(output), TaskStatus::Completed) => PhaseDisposition::Completed(output),
            (Ok(output), TaskStatus::AwaitingDecision) => PhaseDisposition::Decision(output),
            (Err(error @ KvistError::TaskLocallyBlocked { .. }), TaskStatus::Blocked) => {
                PhaseDisposition::LocallyBlocked(error)
            }
            (
                Err(
                    error @ (KvistError::TaskDeferred { .. }
                    | KvistError::TaskRefinementDeferred { .. }),
                ),
                TaskStatus::Pending,
            ) => PhaseDisposition::PreflightDeferred(error),
            (Err(error @ KvistError::TaskAttemptDeferred { .. }), TaskStatus::Pending) => {
                PhaseDisposition::AttemptDeferred(error)
            }
            (Err(error @ KvistError::ContinuousComponentFenced { .. }), TaskStatus::Pending)
                if pause.is_none() && after == *queue && revisions.is_empty() =>
            {
                self.defer_preflight(&phase, queue)?;
                return Err(error);
            }
            (Err(error), _) => {
                if let Some(retained) = retained
                    && after == *queue
                    && self.journal(&phase)? == before
                {
                    if !matches!(error, KvistError::TaskRunCancelled { .. }) {
                        return Ok(PhaseDisposition::ProjectionLost(error));
                    }
                    let running = self
                        .read()?
                        .ok_or_else(|| fail("verification receipt disappeared"))?;
                    if let State::Running {
                        ref registration, ..
                    } = running.state
                    {
                        let base = tree::entries(self.context, &self.binding.base)?;
                        let pinned = tree::entries(self.context, &self.saved_tree(&retained)?)?;
                        self.check_projection(registration, &self.binding.base, &base, &pinned)?;
                        self.write(&retained, &running)?;
                    }
                }
                return Err(error);
            }
            (Ok(_), _) => {
                return Err(fail(
                    "detached attempt has no reconciled terminal disposition",
                ));
            }
        };
        if sav::take_interrupted() {
            return Err(KvistError::TaskRunCancelled {
                task_id: task.public_id().to_owned(),
                reason: "Interrupted after execution; no later phase was started.".into(),
            });
        }
        if matches!(disposition, PhaseDisposition::PreflightDeferred(_)) {
            reject(
                after != *queue || !revisions.is_empty(),
                "deferred preflight reported effects or changed the canonical queue",
            )?;
            if let Err(error) = self.defer_preflight(&phase, queue) {
                return Ok(PhaseDisposition::ProjectionLost(error));
            }
            return Ok(disposition);
        }
        queue::compatible_queue(queue, &after, &self.binding.definition)?;
        reject(
            queue
                .tasks
                .iter()
                .zip(&after.tasks)
                .any(|(before, after)| before.id != task.id && before != after),
            "another task changed while the detached phase was running",
        )?;
        ensure_component_attempts_recovered_except(&self.context.component_dir, &after, None)?;
        if let Err(error) = self.park_applied(
            &phase,
            &revisions,
            (executed.status == TaskStatus::Completed).then_some(executed),
        ) {
            return Ok(PhaseDisposition::ProjectionLost(error));
        }
        Ok(disposition)
    }

    pub(super) fn defer_preflight(&self, phase: &Phase, queue: &TaskQueue) -> Result<()> {
        self.lock()?;
        let record = self
            .read()?
            .ok_or_else(|| fail("deferred preflight has no shelf receipt"))?;
        let State::Running {
            registration,
            phase: active,
            journal_before,
        } = &record.state
        else {
            return Err(fail("deferred preflight has no running phase"));
        };
        self.require_binding(&record)?;
        reject(active != phase, "deferred phase changed before parking")?;
        let base = tree::entries(self.context, &self.binding.base)?;
        let expected = tree::entries(self.context, &self.saved_tree(&record)?)?;
        self.check_projection(registration, &self.binding.base, &base, &expected)?;
        self.require_anchor()?;
        reject(
            !journal_before.suffix(&self.journal(phase)?)?.is_empty()
                || read_queue(&self.context.component_dir)? != *queue,
            "deferred preflight changed the canonical queue or attempt journal",
        )?;
        self.write(
            &Record {
                state: State::Parked {
                    registration: registration.clone(),
                },
                ..record.clone()
            },
            &record,
        )
    }

    pub(super) fn require_completions(
        &self,
        record: &Record,
        phases: &[String],
        live: &TaskQueue,
        target: &TaskQueue,
    ) -> Result<()> {
        self.require_unpublished_phases(record, target)?;
        for id in phases {
            let task =
                task_by_id(&live.tasks, id).ok_or_else(|| fail("delivery phase disappeared"))?;
            if task.status != TaskStatus::Completed || task_by_id(&target.tasks, id) == Some(task) {
                continue;
            }
            let completion = record.completed.get(id).ok_or_else(|| {
                fail(format!(
                    "completed phase {id:?} has no authenticated private disposition"
                ))
            })?;
            reject(
                completion.task_digest != digest(&encode(task)?),
                "completed private phase disposition changed",
            )?;
            completion
                .journal
                .suffix(&self.journal(&completion.phase)?)?;
        }
        Ok(())
    }

    pub(super) fn require_unpublished_phases(
        &self,
        record: &Record,
        target: &TaskQueue,
    ) -> Result<()> {
        for id in record.completed.keys() {
            if task_by_id(&target.tasks, id).is_some_and(|task| {
                task.status == TaskStatus::Completed || task.acceptance_id.is_some()
            }) {
                return Err(KvistError::DetachedShelfPublicationConflict {
                    reason: format!(
                        "private phase {id:?} is already recorded in the committed queue without this shelf's landing"
                    ),
                });
            }
        }
        Ok(())
    }
}

pub(super) fn released_dependencies(
    item: &str,
    task: &Task,
    live: &TaskQueue,
    committed: &TaskQueue,
) -> Result<bool> {
    if !task_is_ready(task, &live.tasks) {
        return Ok(false);
    }
    Ok(unpublished_dependency(item, task, live, committed)?.is_none())
}

pub(super) fn unpublished_dependency<'a>(
    item: &str,
    task: &'a Task,
    live: &'a TaskQueue,
    committed: &TaskQueue,
) -> Result<Option<&'a Task>> {
    let groups = continuous::item_groups(&live.tasks)?;
    let Some(own) = groups.get(item).filter(|ids| ids.contains(&task.id)) else {
        return Err(fail("task is not a phase of this delivery item"));
    };
    let mut pending = task
        .depends_on
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>();
    let mut visited = BTreeSet::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id) {
            continue;
        }
        let dependency = task_by_id(&live.tasks, id)
            .ok_or_else(|| fail("detached execution dependency disappeared"))?;
        if !own.iter().any(|own| own == id) {
            let completed = |id: &str| {
                task_by_id(&live.tasks, id).is_some_and(|task| task.status == TaskStatus::Completed)
                    && task_by_id(&committed.tasks, id)
                        .is_some_and(|task| task.status == TaskStatus::Completed)
            };
            let released = if let Some((_, phases)) = groups
                .iter()
                .find(|(_, ids)| ids.iter().any(|phase| phase == id))
            {
                phases.iter().all(|member| completed(member))
            } else {
                completed(id)
            };
            if !released {
                return Ok(Some(dependency));
            }
        }
        pending.extend(dependency.depends_on.iter().map(String::as_str));
    }
    Ok(None)
}
