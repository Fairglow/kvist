use crate::config::ProjectConfig;
use crate::task_commands::{
    ATTEMPT_SCHEMA_VERSION, MAX_ATTEMPT_EVENTS, RecoveryReport, assess_attempt_journal,
    continuous::item_groups, contract_gate, ensure_task_attempt_recovered,
    legacy_trailing_prepared, read_attempt_journal, replace_queue_if_unchanged, retry_all,
    task_by_id, validate_finalization_identity, verification_pause,
};
use crate::task_queue::{FinalizeDispositionArgument, Task, TaskQueue, TaskStatus, Timestamp};

use super::*;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RestartPlan {
    target: Binding,
    approval: String,
    queue_before: String,
    queue_after: String,
    updates: Vec<ResetPhase>,
    at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResetPhase {
    id: String,
    status: TaskStatus,
    journal_before: String,
    reset: Option<ResetAttempt>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct ResetAttempt {
    attempt: String,
    journal_after: String,
}

impl ResetPhase {
    fn changes(&self) -> bool {
        self.status != TaskStatus::Pending || self.reset.is_some()
    }

    fn journal_after(&self) -> &str {
        self.reset
            .as_ref()
            .map_or(&self.journal_before, |reset| &reset.journal_after)
    }
}

impl Store<'_> {
    pub(super) fn restart(
        &self,
        record: &Record,
        config: &ProjectConfig,
        command: &str,
        supplied: Option<&str>,
        batch: bool,
        refresh_config: impl Fn() -> Result<ProjectConfig>,
    ) -> Result<RecoveryReport> {
        retry_all::ensure_no_pending(&self.context.component_dir)?;
        let queue_path = self.binding.project.join(self.queue_path());
        let queue_text = tree::read_exact_marker(&queue_path, MAX_SCOPE_FILE_BYTES)?;
        let live = parse(&queue_text)?;
        let committed = self.require_inputs(config, &live)?;
        let queue_before = digest(queue_text.as_bytes());
        if let State::Restarting { plan } = &record.state {
            reject(
                plan.target != self.binding,
                "restart target, baseline, definition or approved policy changed; restore those inputs before resuming",
            )?;
            self.preflight_restart(plan, &live, &queue_before)?;
            let Some(supplied) = supplied else {
                return Ok(restart_preview(
                    command,
                    &plan.approval,
                    &plan.updates,
                    true,
                ));
            };
            reject(supplied != plan.approval, "shelf restart approval is stale")?;
            return self.finish_restart(record, plan, refresh_config);
        }
        reject(
            matches!(
                record.state,
                State::Published { .. } | State::Landing { .. } | State::Fresh
            ),
            "restart requires retained unpublished effects; recover a prepared landing first and never restart published work",
        )?;
        self.saved_lineage(record)?;
        let phases = item_groups(&live.tasks)?
            .remove(&self.binding.item)
            .ok_or_else(|| fail("the delivery item is no longer in the approved task queue"))?;
        let old_base = tree::entries(self.context, &record.binding.base)?;
        let old_queue = self.committed_queue(&old_base)?;
        self.require_unpublished_phases(record, &committed)?;
        let published_phase = |task: &Task| {
            (phases.contains(&task.id) || task.public_id() == self.binding.item)
                && (task.status == TaskStatus::Completed || task.acceptance_id.is_some())
        };
        let mut published = BTreeSet::new();
        for task in committed
            .tasks
            .iter()
            .chain(&old_queue.tasks)
            .filter(|task| published_phase(task))
        {
            reject(
                !phases.contains(&task.id)
                    || task_by_id(&old_queue.tasks, &task.id) != Some(task)
                    || task_by_id(&committed.tasks, &task.id) != Some(task)
                    || task_by_id(&live.tasks, &task.id) != Some(task)
                    || record.completed.contains_key(&task.id),
                "cannot restart: an already published phase changed",
            )?;
            published.insert(&task.id);
        }
        let resettable = phases
            .iter()
            .filter(|id| !published.contains(id))
            .cloned()
            .collect::<Vec<_>>();
        reject(
            resettable.is_empty(),
            "cannot restart an item with no unpublished phases",
        )?;
        let by_id = live
            .tasks
            .iter()
            .map(|task| (task.id.as_str(), task))
            .collect();
        let mut updates = Vec::new();
        for task in &live.tasks {
            if resettable.contains(&task.id) {
                updates.push(self.reset_phase(record, task)?);
            } else {
                reject(
                    task.status == TaskStatus::Completed
                        && queue::depends_on(&by_id, task, &resettable),
                    &format!(
                        "cannot restart while completed task {:?} depends on this work",
                        task.public_id()
                    ),
                )?;
                reject(
                    task.recovery_state.is_some(),
                    "another task needs attempt recovery before this shelf can restart",
                )?;
                ensure_task_attempt_recovered(&self.context.component_dir, task, None)?;
            }
        }
        let approval = if batch {
            let affected = live
                .tasks
                .iter()
                .filter(|task| resettable.contains(&task.id))
                .collect::<Vec<_>>();
            digest(&encode(&(
                "kvist-bulk-shelf-restart-v1",
                record,
                &self.binding,
                &affected,
                &updates,
            ))?)
        } else {
            digest(&encode(&(
                "kvist-shelf-restart-v1",
                record,
                &self.binding,
                &queue_before,
                &updates,
            ))?)
        };
        let Some(supplied) = supplied else {
            return Ok(restart_preview(command, &approval, &updates, false));
        };
        reject(
            supplied != approval,
            "shelf restart approval is stale; refresh the preview",
        )?;
        let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
        let after = reset_queue(live.clone(), &updates, &at)?;
        let plan = RestartPlan {
            target: self.binding.clone(),
            approval,
            queue_before,
            queue_after: digest(after.as_bytes()),
            updates,
            at,
        };
        self.lock()?;
        self.require_inputs(&refresh_config()?, &live)?;
        reject(
            tree::read_exact_marker(&queue_path, MAX_SCOPE_FILE_BYTES)? != queue_text,
            "queue changed before recording the approved restart",
        )?;
        self.preflight_restart(&plan, &live, &plan.queue_before)?;
        self.archive("restart", record)?;
        let restarting = Record {
            state: State::Restarting { plan: plan.clone() },
            ..record.clone()
        };
        self.write(&restarting, record)?;
        self.finish_restart(&restarting, &plan, refresh_config)
    }

    fn reset_phase(&self, record: &Record, task: &Task) -> Result<ResetPhase> {
        reject(
            task.status == TaskStatus::AwaitingDecision || task.acceptance_id.is_some(),
            &format!(
                "resolve the decision or acceptance state for {:?} before restarting",
                task.id
            ),
        )?;
        let path = existing_attempt_path(&self.context.component_dir, &task.id);
        let journal = read_attempt_journal(&path)?;
        reject(
            legacy_trailing_prepared(&journal.events),
            "reconcile legacy task evidence before restarting",
        )?;
        let latest = journal
            .events
            .iter()
            .rev()
            .find(|event| event.get("schema_version").is_some());
        let latest_id = latest
            .and_then(|event| event["attempt_id"].as_str())
            .map(str::to_owned);
        reject(
            latest.is_some_and(|event| event["phase"] == contract_gate::HELD),
            "retained failed public-contract assertions need separate development or human arbitration",
        )?;
        let already_reset = latest.is_some_and(|event| {
            event["phase"] == "human-finalized" && event["disposition"] == "reset"
        });
        let pause = !already_reset
            && journal
                .events
                .iter()
                .rev()
                .filter(|event| event.get("schema_version").is_some())
                .take_while(|event| event["attempt_id"].as_str() == latest_id.as_deref())
                .any(|event| event["phase"] == verification_pause::PHASE);
        let count = journal.events.len();
        let assessed = assess_attempt_journal(&path, journal, &task.id, self.secret)?;
        let unresolved = assessed
            .attempts
            .iter()
            .filter(|(_, attempt)| !attempt.is_fully_recovered(TaskStatus::Pending))
            .map(|(id, _)| id.as_str())
            .collect::<BTreeSet<_>>();
        let need_reset = pause || !unresolved.is_empty() || task.recovery_state.is_some();
        let reset = if need_reset {
            let attempt =
                latest_id.ok_or_else(|| fail("unresolved task has no exact attempt identity"))?;
            let phase = Phase {
                task_id: task.id.clone(),
                kind: task.kind,
                attempt: attempt.clone(),
            };
            reject(
                count >= MAX_ATTEMPT_EVENTS
                    || unresolved.iter().any(|id| *id != attempt)
                    || task
                        .recovery_state
                        .as_ref()
                        .is_some_and(|state| state.attempt_id != attempt),
                "restart cannot disposition multiple or mismatched attempts",
            )?;
            let current = self.journal(&phase)?;
            reject(
                digest(current.as_bytes()) != assessed.digest,
                "attempt changed during restart preview",
            )?;
            let boundary = match &record.state {
                State::Running {
                    phase: active,
                    journal_before,
                    ..
                } if active == &phase => Some(journal_before),
                _ => record
                    .saved
                    .as_ref()
                    .filter(|pin| pin.phase == phase)
                    .map(|pin| &pin.journal)
                    .or_else(|| {
                        record
                            .completed
                            .get(&task.id)
                            .filter(|done| done.phase == phase)
                            .map(|done| &done.journal)
                    }),
            }
            .ok_or_else(|| {
                fail(format!(
                    "attempt {attempt:?} for {:?} does not belong to this shelf",
                    task.id
                ))
            })?;
            boundary.suffix(&current)?;
            validate_finalization_identity(
                &path,
                &read_attempt_journal(&path)?,
                &task.id,
                &attempt,
            )?;
            let after = reset_journal(current, &task.id, &attempt)?;
            Some(ResetAttempt {
                attempt,
                journal_after: digest(after.as_bytes()),
            })
        } else {
            None
        };
        Ok(ResetPhase {
            id: task.id.clone(),
            status: task.status,
            journal_before: assessed.digest,
            reset,
        })
    }

    fn preflight_restart(
        &self,
        plan: &RestartPlan,
        live: &TaskQueue,
        queue: &str,
    ) -> Result<Option<String>> {
        let after = if queue == plan.queue_before {
            let after = reset_queue(live.clone(), &plan.updates, &plan.at)?;
            reject(
                digest(after.as_bytes()) != plan.queue_after,
                "cannot reproduce the approved restart queue",
            )?;
            Some(after)
        } else {
            reject(
                queue != plan.queue_after,
                "queue changed outside the approved shelf restart",
            )?;
            None
        };
        for update in &plan.updates {
            let path = existing_attempt_path(&self.context.component_dir, &update.id);
            let current = read_attempt_journal(&path)?.digest;
            reject(
                current != update.journal_after()
                    && (after.is_none() || current != update.journal_before),
                "attempt changed outside the approved shelf restart",
            )?;
        }
        Ok(after)
    }

    fn finish_restart(
        &self,
        record: &Record,
        plan: &RestartPlan,
        refresh_config: impl Fn() -> Result<ProjectConfig>,
    ) -> Result<RecoveryReport> {
        self.lock()?;
        self.require_anchor()?;
        let generation = self.next_fresh_generation()?;
        let queue_path = self.binding.project.join(self.queue_path());
        let current = tree::read_exact_marker(&queue_path, MAX_SCOPE_FILE_BYTES)?;
        let before = digest(current.as_bytes());
        let live = parse(&current)?;
        let after = self.preflight_restart(plan, &live, &before)?;
        self.require_inputs(&refresh_config()?, &live)?;
        for update in &plan.updates {
            if let Some(reset) = &update.reset {
                let task = task_by_id(&live.tasks, &update.id)
                    .ok_or_else(|| fail("restart phase disappeared"))?;
                let phase = Phase {
                    task_id: update.id.clone(),
                    kind: task.kind,
                    attempt: reset.attempt.clone(),
                };
                let current = self.journal(&phase)?;
                let observed = digest(current.as_bytes());
                if observed == reset.journal_after {
                    continue;
                }
                reject(
                    after.is_none() || observed != update.journal_before,
                    "attempt changed during restart",
                )?;
                let replacement = reset_journal(current, &update.id, &reset.attempt)?;
                reject(
                    digest(replacement.as_bytes()) != reset.journal_after,
                    "cannot reproduce the approved attempt reset",
                )?;
                self.lock()?;
                replace_file_atomically(
                    &existing_attempt_path(&self.context.component_dir, &update.id),
                    &replacement,
                )?;
            }
        }
        if let Some(after) = after {
            self.lock()?;
            self.require_anchor()?;
            replace_queue_if_unchanged(&queue_path, &after, &plan.queue_before)?;
        }
        let after = tree::read_exact_marker(&queue_path, MAX_SCOPE_FILE_BYTES)?;
        reject(
            digest(after.as_bytes()) != plan.queue_after,
            "restart queue changed before reconciliation",
        )?;
        let live = parse(&after)?;
        self.preflight_restart(plan, &live, &plan.queue_after)?;
        self.require_inputs(&refresh_config()?, &live)?;
        self.write(
            &Record {
                binding: self.binding.clone(),
                state: State::Fresh,
                saved: None,
                completed: BTreeMap::new(),
                replay_verification: Vec::new(),
                reconciliation: None,
                generation,
                ..record.clone()
            },
            record,
        )?;
        Ok(RecoveryReport::baseline_result(
            format!(
                "Restarted `{}` from the approved committed baseline. The original workspace and attempt history were retained. No work started.",
                self.binding.item
            ),
            true,
        ))
    }
}

fn reset_journal(mut text: String, task: &str, attempt: &str) -> Result<String> {
    let event = serde_json::json!({
        "schema_version": ATTEMPT_SCHEMA_VERSION,
        "task_id": task,
        "attempt_id": attempt,
        "phase": "human-finalized",
        "disposition": "reset",
    });
    text.push_str(&event.to_string());
    text.push('\n');
    reject(
        text.len() as u64 > MAX_ATTEMPT_JOURNAL_BYTES,
        "restart would exceed the journal byte limit",
    )?;
    Ok(text)
}

fn reset_queue(mut queue: TaskQueue, updates: &[ResetPhase], at: &Timestamp) -> Result<String> {
    for update in updates.iter().filter(|update| update.changes()) {
        let task = queue
            .tasks
            .iter_mut()
            .find(|task| task.id == update.id)
            .ok_or_else(|| fail("restart phase disappeared"))?;
        task.status = TaskStatus::Pending;
        task.blocked_reason = None;
        task.timestamps.completed_at = None;
        task.timestamps.updated_at = at.clone();
        task.recovery_state = None;
        task.disposition = Some(FinalizeDispositionArgument::Reset);
    }
    let text = crate::task_queue::serialize(&queue)
        .map_err(|error| fail(format!("restart queue is invalid: {error}")))?;
    parse(&text)?;
    Ok(text)
}

fn parse(text: &str) -> Result<TaskQueue> {
    crate::task_queue::parse(text)
        .map_err(|error| fail(format!("restart queue is invalid: {error}")))
}

fn restart_preview(
    command: &str,
    approval: &str,
    updates: &[ResetPhase],
    resuming: bool,
) -> RecoveryReport {
    let phases = updates
        .iter()
        .map(|update| {
            format!(
                "- `{}` ({})",
                update.id,
                crate::task_commands::status_name(update.status)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let lead = if resuming {
        "An interrupted restart can be reconciled."
    } else {
        "**Nothing has changed.**"
    };
    RecoveryReport::preview(
        format!(
            "{lead} Restart from the current approved committed baseline. These phases will run again:\n\n{phases}\n\nThe prior shelf and attempt chain will be retained. No task will start or be accepted."
        ),
        approval.to_owned(),
        command,
    )
}
