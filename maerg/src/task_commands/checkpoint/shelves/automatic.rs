use crate::task_commands::{
    ATTEMPT_SCHEMA_VERSION, MAX_ATTEMPT_EVENTS, assess_attempt_journal, continuous,
    current_queue_digest, read_attempt_journal, read_queue, read_queue_snapshot,
    replace_queue_if_unchanged, task_by_id, verification_pause,
};
use crate::task_queue::{TaskQueue, TaskStatus, Timestamp};

use super::*;

pub(in crate::task_commands) const DISCARDED: &str = "private-attempt-discarded";

impl Store<'_> {
    pub(super) fn discover(&self) -> Result<Option<Record>> {
        let scope = self.storage_scope()?;
        if !scope.open(self.context)? || path_metadata(&self.slot)?.is_none() {
            return Ok(None);
        }
        let record = read_record(&self.slot, self.secret)?;
        scope.require_owner(self.context, &record, &self.key)?;
        Ok(Some(record))
    }

    fn storage_scope(&self) -> Result<Scope> {
        Ok(Scope {
            directory: parent_dir(&self.slot)?.to_owned(),
            namespace: self.scope.clone(),
            git_dir: self.binding.git_dir.clone(),
            component: self.binding.component.clone(),
        })
    }

    pub(super) fn discard(&self, record: Option<&Record>, phases: &[String]) -> Result<bool> {
        self.lock()?;
        let changed = !phases.is_empty() && self.reset_unpublished(record, phases)?;
        if let Some(record) = record
            && let Err(error) = self.remove_projection(record)
        {
            tracing::debug!(%error, "could not remove an inactive private checkout");
        }
        if let Err(error) = self.quarantine(record) {
            tracing::debug!(%error, "could not remove a discarded snapshot from storage");
        }
        Ok(changed)
    }

    fn reset_unpublished(&self, record: Option<&Record>, phases: &[String]) -> Result<bool> {
        self.lock()?;
        let (mut queue, queue_digest) = read_queue_snapshot(&self.context.component_dir)?;
        let mut committed = None;
        let mut changed = false;
        for task in queue.tasks.iter_mut().filter(|task| {
            phases.contains(&task.id)
                && task.acceptance_id.is_none()
                && !matches!(
                    task.status,
                    TaskStatus::Blocked | TaskStatus::AwaitingDecision
                )
        }) {
            let path = existing_attempt_path(&self.context.component_dir, &task.id);
            let journal = read_attempt_journal(&path)?;
            let Some(latest) = journal
                .events
                .iter()
                .rev()
                .find(|event| event.get("schema_version").is_some())
            else {
                continue;
            };
            let Some(attempt) = latest["attempt_id"]
                .as_str()
                .filter(|id| valid_attempt_id(id))
                .map(str::to_owned)
            else {
                continue;
            };
            let already_discarded = latest["phase"] == DISCARDED;
            let owned = |phase: &Phase| phase.task_id == task.id && phase.attempt == attempt;
            let recorded = record.is_some_and(|record| {
                record
                    .completed
                    .get(&task.id)
                    .is_some_and(|phase| owned(&phase.phase))
                    || record.saved.as_ref().is_some_and(|pin| owned(&pin.phase))
                    || matches!(&record.state, State::Running { phase, .. } if owned(phase))
            });
            if !recorded
                && !journal.events.iter().any(|event| {
                    event["attempt_id"] == attempt
                        && event["phase"] == "prepared"
                        && event["private_projection"] == true
                })
            {
                continue;
            }
            let events = journal.events.len();
            let verification = latest["phase"] == verification_pause::PHASE;
            let assessed = assess_attempt_journal(&path, journal, &task.id, self.secret)?;
            let evidence = assessed
                .attempts
                .get(&attempt)
                .ok_or_else(|| fail("missing private attempt evidence"))?;
            if !recorded
                && !evidence.prepared.as_ref().is_some_and(|prepared| {
                    prepared.private_projection && !prepared.authentication_tag.is_empty()
                })
            {
                continue;
            }
            if task.status == TaskStatus::Pending
                && task.recovery_state.is_none()
                && !verification
                && evidence.is_fully_recovered(TaskStatus::Pending)
            {
                continue;
            }
            let committed = match &committed {
                Some(queue) => queue,
                None => committed.insert(committed_queue(self.context, &self.binding.base)?),
            };
            if task_by_id(&committed.tasks, &task.id).is_some_and(|published| {
                published.status == TaskStatus::Completed || published.acceptance_id.is_some()
            }) {
                continue;
            }
            if !already_discarded {
                reject(
                    events >= MAX_ATTEMPT_EVENTS,
                    "private attempt journal has no room for its disposition",
                )?;
                let mut text = self.journal(&Phase {
                    task_id: task.id.clone(),
                    kind: task.kind,
                    attempt: attempt.to_owned(),
                })?;
                reject(
                    digest(text.as_bytes()) != assessed.digest,
                    "attempt changed before discard",
                )?;
                text.push_str(
                    &serde_json::json!({
                        "schema_version": ATTEMPT_SCHEMA_VERSION,
                        "task_id": task.id,
                        "attempt_id": attempt,
                        "phase": DISCARDED,
                    })
                    .to_string(),
                );
                text.push('\n');
                reject(
                    text.len() as u64 > MAX_ATTEMPT_JOURNAL_BYTES,
                    "private attempt disposition exceeds the journal bound",
                )?;
                replace_file_atomically(&path, &text)?;
            }
            task.status = TaskStatus::Pending;
            task.blocked_reason = None;
            task.recovery_state = None;
            task.timestamps.completed_at = None;
            task.timestamps.updated_at =
                Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
            changed = true;
        }
        if changed {
            self.lock()?;
            self.require_anchor()?;
            let after =
                crate::task_queue::serialize(&queue).map_err(|error| fail(error.to_string()))?;
            replace_queue_if_unchanged(
                &self.context.component_dir.join("TODOS.yaml"),
                &after,
                &queue_digest,
            )?;
        }
        Ok(changed)
    }

    fn quarantine(&self, record: Option<&Record>) -> Result<()> {
        if !self.storage_scope()?.open(self.context)? {
            return Ok(());
        }
        let scope = parent_dir(&self.slot)?;
        let storage = parent_dir(scope)?;
        let Some(metadata) = path_metadata(&self.slot)? else {
            return Ok(());
        };
        // A landing stage may contain user data displaced before publication.
        let preserve = match record {
            Some(record) => matches!(record.state, State::Landing { .. }),
            None => {
                metadata.is_dir()
                    && fs::read_dir(&self.slot).map_or(true, |mut entries| {
                        entries.any(|entry| {
                            entry.map_or(true, |entry| {
                                entry
                                    .file_name()
                                    .as_encoded_bytes()
                                    .starts_with(b"landing-")
                            })
                        })
                    })
            }
        };
        let scope_dir = private_dir(scope)?;
        let trash = io(tempfile::Builder::new()
            .prefix("discarded-")
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir_in(storage))?;
        renameat2(
            &scope_dir,
            self.key.as_str(),
            private_dir(trash.path())?,
            "slot",
            RenameFlags::RENAME_NOREPLACE,
        )
        .map_err(|error| fail(format!("cannot retire the private cache slot: {error}")))?;
        if preserve {
            let _ = trash.keep();
        } else {
            io(trash.close())?;
        }
        sync_directory(scope)
    }

    fn remove_projection(&self, record: &Record) -> Result<()> {
        let registration = match &record.state {
            State::Running { registration, .. }
            | State::Parked { registration }
            | State::Landing { registration, .. }
            | State::Published { registration, .. } => registration,
            _ => return Ok(()),
        };
        let projected = self.projected_at(&record.binding.base);
        if path_metadata(&projected.project_dir)?.is_none() {
            return Ok(());
        }
        reject(
            self.registration(&projected, &record.binding.base)? != *registration,
            "refusing to remove an unrecognized worktree registration",
        )?;
        let checkout = projected
            .project_dir
            .to_str()
            .ok_or_else(|| fail("private checkout path is not UTF-8"))?;
        git(
            self.context,
            None,
            &["worktree", "remove", "--force", "--force", "--", checkout],
            &[],
            MAX_GIT_OUTPUT,
        )?;
        Ok(())
    }
}

pub(super) fn active(
    store: &Store<'_>,
    phases: &[String],
    reuse: bool,
    queue: &TaskQueue,
) -> Result<(Option<Record>, bool)> {
    let record = match store.discover() {
        Ok(record) => record,
        Err(error) => {
            tracing::debug!(%error, "ignoring an invalid private snapshot");
            return Ok((None, store.discard(None, phases)?));
        }
    };
    if record.is_none()
        && !phases.iter().any(|id| {
            task_by_id(&queue.tasks, id).is_some_and(|task| {
                task.acceptance_id.is_none()
                    && !matches!(
                        task.status,
                        TaskStatus::Blocked | TaskStatus::AwaitingDecision
                    )
                    && verification_pause::private_attempt(store.context, task)
                        .is_ok_and(|private| private)
            })
        })
    {
        return Ok((None, false));
    }
    let mut store = store.clone();
    if let Some(record) = &record {
        store.generation = record.generation;
        if reuse && matches!(record.state, State::Parked { .. } | State::Fresh) {
            return Ok((Some(record.clone()), false));
        }
        if matches!(record.state, State::Landing { .. })
            && store.reconcile_landing(record, reuse, queue)?
        {
            store.retire_landing(record)?;
            return Ok((None, true));
        }
    }
    let phases = if record
        .as_ref()
        .is_some_and(|record| matches!(record.state, State::Published { .. }))
    {
        &[]
    } else {
        phases
    };
    Ok((None, store.discard(record.as_ref(), phases)?))
}

impl Store<'_> {
    pub(super) fn retire_landing(&self, prepared: &Record) -> Result<()> {
        let current = self.discover().unwrap_or_else(|error| {
            tracing::debug!(%error, "could not read the completed checkpoint receipt");
            None
        });
        let published = current.as_ref().filter(|record| {
            record.generation == prepared.generation
                && record.binding == prepared.binding
                && matches!(record.state, State::Published { .. })
        });
        self.discard(Some(published.unwrap_or(prepared)), &[])?;
        Ok(())
    }
}

pub(in crate::task_commands) fn maintain_for_shared(
    context: &TaskContext,
    policy: &str,
    secret: &[u8],
    lock: &TaskLock,
    retain_compatible: bool,
) -> Result<()> {
    if path_metadata(&context.project_dir.join(".git"))?.is_none() {
        return Ok(());
    }
    let queue = read_queue(&context.component_dir)?;
    let groups = item_phases(&queue);
    if groups.is_empty() {
        return Ok(());
    }
    if path_metadata(&context.project_dir.join(STORAGE))?.is_none()
        && !queue.tasks.iter().any(|task| {
            task.item.is_some()
                && crate::task_commands::verification_pause::private_attempt(context, task)
                    .unwrap_or_else(|error| {
                        tracing::debug!(%error, "could not inspect private attempt provenance");
                        false
                    })
        })
    {
        return Ok(());
    }
    let target = Target::shared(context)?;
    let definition = continuous::definition_digest(&queue)?;
    for (item, phases) in groups {
        let store = Store::at_target(
            context,
            Some(lock),
            secret,
            (&item, &definition, policy),
            &target,
            0,
        )?;
        active(&store, &phases, retain_compatible, &queue)?;
    }
    Ok(())
}

pub(super) fn item_phases(queue: &TaskQueue) -> BTreeMap<String, Vec<String>> {
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for task in &queue.tasks {
        if let Some(item) = &task.item {
            groups
                .entry(item.clone())
                .or_default()
                .push(task.id.clone());
        }
    }
    groups
}

pub(in crate::task_commands) fn needs_attention(
    context: &TaskContext,
    queue: &TaskQueue,
) -> Result<bool> {
    let detached = crate::config::load(&context.project_dir)?
        .task_run
        .uses_detached();
    if !detached {
        let private = queue
            .tasks
            .iter()
            .filter(|task| {
                task.item.is_some()
                    && task.acceptance_id.is_none()
                    && matches!(task.status, TaskStatus::InProgress | TaskStatus::Completed)
                    && verification_pause::private_attempt(context, task)
                        .is_ok_and(|private| private)
            })
            .collect::<Vec<_>>();
        if private.is_empty() {
            return Ok(false);
        }
        let (head, _) = head_target(context)?;
        let committed = committed_queue(context, &head)?;
        return Ok(private.iter().any(|task| {
            !task_by_id(&committed.tasks, &task.id)
                .is_some_and(|phase| phase.status == TaskStatus::Completed)
        }));
    }
    Ok(queue
        .tasks
        .iter()
        .any(|task| task.status == TaskStatus::InProgress)
        || unpublished_completion(context, queue, None)?
        || queue
            .tasks
            .iter()
            .all(|task| task.status == TaskStatus::Completed)
            && !final_state_current(context)?)
}

fn committed_queue(context: &TaskContext, head: &str) -> Result<TaskQueue> {
    let path = Snapshot {
        component: component_name(context)?,
        entries: BTreeMap::new(),
    }
    .repo_path("TODOS.yaml");
    super::queue::parse_queue(&git(
        context,
        None,
        &["show", &format!("{head}:{path}")],
        &[],
        MAX_SCOPE_FILE_BYTES,
    )?)
}

pub(super) fn unpublished_completion(
    context: &TaskContext,
    queue: &TaskQueue,
    selected: Option<&str>,
) -> Result<bool> {
    let groups = item_phases(queue);
    let completed = groups
        .iter()
        .filter(|(key, phases)| {
            selected.is_none_or(|id| id == *key) && schedule::completed(queue, phases)
        })
        .map(|(_, phases)| phases)
        .collect::<Vec<_>>();
    if completed.is_empty() {
        return Ok(false);
    }
    let (head, _) = head_branch(context)?;
    let committed = committed_queue(context, &head)?;
    Ok(completed
        .iter()
        .any(|phases| !schedule::completed(&committed, phases)))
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
    let report: serde_json::Value = serde_json::from_slice(&bytes).map_err(|error| {
        fail(format!(
            "cannot read component finalization report: {error}"
        ))
    })?;
    Ok(report["state"] == "awaiting-approval"
        && report["human_acceptance"] == false
        && report["queue_digest"] == current_queue_digest(&context.component_dir)?)
}
