use super::*;
use crate::file_io::read_text_bounded;

pub(in crate::task_commands) const OPERATION: &str = "bulk-task-retry";
const PENDING: &str = ".kvist/task-retry-pending.json";
const MAX_PLAN_BYTES: usize = 16 * 1024 * 1024;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Plan {
    component: String,
    queue_before: String,
    targets: Vec<Target>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Target {
    id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    item: Option<String>,
    status: TaskStatus,
    journal_before: String,
    reset: Option<JournalReset>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct JournalReset {
    attempt_id: String,
    journal_after: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    version: u8,
    plan: Plan,
    at: Timestamp,
    queue_after: String,
    tag: String,
}

impl Target {
    fn public_id(&self) -> &str {
        self.item.as_deref().unwrap_or(&self.id)
    }

    fn changes(&self) -> bool {
        self.status != TaskStatus::Pending || self.reset.is_some()
    }

    fn after(&self) -> &str {
        self.reset
            .as_ref()
            .map_or(&self.journal_before, |reset| &reset.journal_after)
    }
}

pub(in crate::task_commands) fn ensure_no_pending(component: &Path) -> Result<()> {
    let path = component.join(PENDING);
    match fs::symlink_metadata(&path) {
        Ok(_) => Err(journal_error(
            &path,
            "interrupted bulk task retry fences other operations; preview `kvist recover COMPONENT task --all`, then repeat its exact approved command",
        )),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(KvistError::Io {
            operation: "inspect bulk retry marker",
            path,
            source,
        }),
    }
}

pub(crate) fn recover(
    project_dir: &Path,
    component: &Path,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    let context = validate_inspection_context(project_dir, component)?;
    let command = format!(
        "kvist recover {} task --all",
        decisions::component_argument(&context.component_path),
    );
    with_recovery_lock(&context, OPERATION, &command, approval, |apply| {
        recover_batch(&context, &command, apply, load_existing_recovery_secret)
    })
}

fn recover_batch(
    context: &TaskContext,
    command: &str,
    apply: Option<(&str, &TaskLock)>,
    load_secret: impl Fn() -> Result<Vec<u8>>,
) -> Result<RecoveryReport> {
    let path = context.component_dir.join(PENDING);
    validate_directory(&context.component_dir.join(".kvist"))?;
    validate_directory(&context.component_dir.join(".kvist-attempts"))?;
    decisions::ensure_no_pending(&context.component_dir)?;
    let identity = component_identity(context)?;
    match read_text_bounded(&path, MAX_PLAN_BYTES) {
        Ok(contents) => {
            let pending: Pending = serde_json::from_str(&contents)
                .map_err(|err| journal_error(&path, &err.to_string()))?;
            if pending.version != 1
                || pending.plan.component != identity
                || pending.tag != tag(&path, &pending, &load_secret()?)?
            {
                return Err(journal_error(
                    &path,
                    "bulk retry plan authentication failed",
                ));
            }
            let approval = token(&path, &pending.plan)?;
            let after = preflight(context, &pending, true)?;
            let Some((supplied, lock)) = apply else {
                return Ok(preview(&pending.plan, command, approval, true));
            };
            check_approval(&path, command, supplied, &approval)?;
            finish(context, lock, &pending, after)?;
            return Ok(applied(&pending.plan));
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(KvistError::Io {
                operation: "read pending bulk retry plan",
                path,
                source,
            });
        }
    }

    let (queue, queue_before) = read_queue_snapshot(&context.component_dir)?;
    let mut secret = None;
    let targets = queue
        .tasks
        .iter()
        .filter(|task| task.status != TaskStatus::Completed)
        .map(|task| prepare_target(context, task, &mut secret, &load_secret))
        .collect::<Result<Vec<_>>>()?;
    let plan = Plan {
        component: identity,
        queue_before,
        targets,
    };
    if !plan.targets.iter().any(Target::changes) {
        return Ok(RecoveryReport {
            state: RecoveryState::AlreadyPending,
            message: format!(
                "No unfinished task needs resetting. Nothing changed.{}",
                pending_list(&plan),
            ),
            approval: None,
            apply_command: None,
        });
    }
    let approval = token(&path, &plan)?;
    let Some((supplied, lock)) = apply else {
        return Ok(preview(&plan, command, approval, false));
    };
    check_approval(&path, command, supplied, &approval)?;
    let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let after = reset_queue(context, queue, &plan, &at)?;
    let mut pending = Pending {
        version: 1,
        plan,
        at,
        queue_after: digest(after.as_bytes()),
        tag: String::new(),
    };
    let exact_after = preflight(context, &pending, false)?;
    lock.revalidate()?;
    if pending
        .plan
        .targets
        .iter()
        .any(|target| target.reset.is_some())
    {
        let secret = secret.ok_or_else(|| journal_error(&path, "missing retry authentication"))?;
        pending.tag = tag(&path, &pending, &secret)?;
        let encoded = encode(&path, &pending)?;
        checked_directory(&context.component_dir.join(".kvist"))?;
        write_new_file_atomically(&path, &encoded)?;
        sync_directory(&context.component_dir.join(".kvist"))?;
        finish(context, lock, &pending, exact_after)?;
    } else {
        publish_queue(context, lock, &pending, &after)?;
    }
    Ok(applied(&pending.plan))
}

fn prepare_target(
    context: &TaskContext,
    task: &Task,
    secret: &mut Option<Vec<u8>>,
    load_secret: &impl Fn() -> Result<Vec<u8>>,
) -> Result<Target> {
    let path = existing_attempt_path(&context.component_dir, &task.id);
    if let Some(state) = &task.recovery_state {
        return Err(journal_error(
            &path,
            &format!(
                "bulk retry refused: task `{}` is explicitly fenced at `{}`; reconcile it first",
                task.public_id(),
                state.attempt_id
            ),
        ));
    }
    let journal = read_attempt_journal(&path)?;
    if legacy_trailing_prepared(&journal.events) {
        return Err(journal_error(
            &path,
            "bulk retry refused: legacy trailing prepared evidence must be reconciled first",
        ));
    }
    let journal_before = journal.digest.clone();
    let events = journal.events.len();
    let mut reset = None;
    if journal
        .events
        .iter()
        .any(|event| event.get("schema_version").is_some())
    {
        let secret = match secret {
            Some(secret) => secret.as_slice(),
            None => secret.insert(load_secret()?).as_slice(),
        };
        let assessed = assess_attempt_journal(&path, journal, &task.id, secret)?;
        let mut unresolved = assessed
            .attempts
            .iter()
            .filter(|(_, attempt)| !attempt.is_fully_recovered(TaskStatus::Pending));
        if let Some((id, attempt)) = unresolved.next() {
            if unresolved.next().is_some() || attempt.recovery_prepared.is_some() {
                return Err(journal_error(
                    &path,
                    "bulk retry refused: ambiguous attempts or authenticated recovery in progress",
                ));
            }
            let current = read_attempt_journal(&path)?;
            if current.digest != journal_before || events >= MAX_ATTEMPT_EVENTS {
                return Err(journal_error(
                    &path,
                    "bulk retry refused: journal changed or cannot hold another record",
                ));
            }
            validate_finalization_identity(&path, &current, &task.id, id)?;
            let content = journal_text(&path)?;
            if digest(content.as_bytes()) != journal_before {
                return Err(journal_error(
                    &path,
                    "attempt evidence changed; preview again",
                ));
            }
            let after = reset_text(&path, content, &task.id, id)?;
            reset = Some(JournalReset {
                attempt_id: id.clone(),
                journal_after: digest(after.as_bytes()),
            });
        }
    }
    Ok(Target {
        id: task.id.clone(),
        item: task.item.clone(),
        status: task.status,
        journal_before,
        reset,
    })
}

fn reset_text(path: &Path, mut text: String, task_id: &str, attempt_id: &str) -> Result<String> {
    if !text.is_empty() && !text.ends_with('\n') {
        text.push('\n');
    }
    text.push_str(&encode(
        path,
        &serde_json::json!({
            "schema_version": ATTEMPT_SCHEMA_VERSION,
            "task_id": task_id,
            "attempt_id": attempt_id,
            "phase": "human-finalized",
            "disposition": "reset",
        }),
    )?);
    text.push('\n');
    if text.len() as u64 > MAX_ATTEMPT_JOURNAL_BYTES {
        return Err(journal_error(
            path,
            "bulk retry record would exceed the journal byte limit",
        ));
    }
    Ok(text)
}

fn reset_queue(
    context: &TaskContext,
    mut queue: TaskQueue,
    plan: &Plan,
    at: &Timestamp,
) -> Result<String> {
    let changes: BTreeSet<_> = plan
        .targets
        .iter()
        .filter(|target| target.changes())
        .map(|target| target.id.as_str())
        .collect();
    for task in &mut queue.tasks {
        if changes.contains(task.id.as_str()) {
            task.status = TaskStatus::Pending;
            task.blocked_reason = None;
            task.timestamps.completed_at = None;
            task.timestamps.updated_at = at.clone();
            task.disposition = Some(crate::task_queue::FinalizeDispositionArgument::Reset);
        }
    }
    let path = queue_path(context);
    let after = serialize(&queue).map_err(|err| journal_error(&path, &err.to_string()))?;
    if after.len() as u64 > MAX_ROOT_TEXT_ARTIFACT_BYTES {
        return Err(journal_error(
            &path,
            "bulk retry would exceed the queue byte limit",
        ));
    }
    Ok(after)
}

fn queue_path(context: &TaskContext) -> PathBuf {
    context
        .component_dir
        .join(ComponentArtifact::TaskQueue.filename())
}

fn preflight(context: &TaskContext, pending: &Pending, resuming: bool) -> Result<Option<String>> {
    let (queue, current) = read_queue_snapshot(&context.component_dir)?;
    let queue_after = if current == pending.plan.queue_before {
        let after = reset_queue(context, queue, &pending.plan, &pending.at)?;
        if digest(after.as_bytes()) != pending.queue_after {
            return Err(journal_error(
                &queue_path(context),
                "bulk retry cannot reproduce the approved queue",
            ));
        }
        Some(after)
    } else if resuming && current == pending.queue_after {
        None
    } else {
        return Err(journal_error(
            &queue_path(context),
            "queue changed outside the approved bulk retry",
        ));
    };
    for target in &pending.plan.targets {
        let path = existing_attempt_path(&context.component_dir, &target.id);
        let current = digest(journal_text(&path)?.as_bytes());
        let valid = match (resuming, queue_after.is_some()) {
            (false, _) => current == target.journal_before,
            (true, true) => current == target.journal_before || current == target.after(),
            (true, false) => current == target.after(),
        };
        if !valid {
            return Err(journal_error(
                &path,
                "attempt evidence changed outside the approved bulk retry",
            ));
        }
    }
    Ok(queue_after)
}

fn finish(
    context: &TaskContext,
    lock: &TaskLock,
    pending: &Pending,
    after: Option<String>,
) -> Result<()> {
    for target in &pending.plan.targets {
        let path = existing_attempt_path(&context.component_dir, &target.id);
        let text = journal_text(&path)?;
        let current = digest(text.as_bytes());
        if current == target.after() {
            continue;
        }
        let Some(reset) = target
            .reset
            .as_ref()
            .filter(|_| current == target.journal_before && after.is_some())
        else {
            return Err(journal_error(
                &path,
                "attempt evidence changed outside the approved bulk retry",
            ));
        };
        let next = reset_text(&path, text, &target.id, &reset.attempt_id)?;
        if digest(next.as_bytes()) != reset.journal_after {
            return Err(journal_error(
                &path,
                "cannot reproduce the approved reset record",
            ));
        }
        lock.revalidate()?;
        replace_file_atomically(&path, &next)?;
    }
    if let Some(after) = after {
        publish_queue(context, lock, pending, &after)?;
    }
    lock.revalidate()?;
    let path = context.component_dir.join(PENDING);
    if current_queue_digest(&context.component_dir)? != pending.queue_after
        || read_text_bounded(&path, MAX_PLAN_BYTES).map_err(|source| KvistError::Io {
            operation: "recheck pending bulk retry plan",
            path: path.clone(),
            source,
        })? != encode(&path, pending)?
    {
        return Err(journal_error(
            &path,
            "queue or pending bulk retry plan changed before cleanup",
        ));
    }
    fs::remove_file(&path).map_err(|source| KvistError::Io {
        operation: "clean up completed bulk retry",
        path,
        source,
    })?;
    sync_directory(&context.component_dir.join(".kvist"))
}

fn publish_queue(
    context: &TaskContext,
    lock: &TaskLock,
    pending: &Pending,
    text: &str,
) -> Result<()> {
    let path = queue_path(context);
    lock.revalidate()?;
    if current_queue_digest(&context.component_dir)? != pending.plan.queue_before {
        return Err(journal_error(
            &path,
            "queue changed outside the approved bulk retry",
        ));
    }
    replace_queue_if_unchanged(&path, text, &pending.plan.queue_before)
}

fn journal_text(path: &Path) -> Result<String> {
    match read_text_bounded(path, MAX_ATTEMPT_JOURNAL_BYTES as usize) {
        Ok(text) => Ok(text),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(String::new()),
        Err(source) => Err(KvistError::Io {
            operation: "read bulk retry attempt evidence",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn component_identity(context: &TaskContext) -> Result<String> {
    context
        .component_dir
        .canonicalize()
        .map(|path| digest(path.as_os_str().as_encoded_bytes()))
        .map_err(|source| KvistError::Io {
            operation: "identify component for bulk retry",
            path: context.component_dir.clone(),
            source,
        })
}

fn encode(path: &Path, value: &impl Serialize) -> Result<String> {
    let encoded =
        serde_json::to_string(value).map_err(|err| journal_error(path, &err.to_string()))?;
    if encoded.len() > MAX_PLAN_BYTES {
        return Err(journal_error(
            path,
            "bulk retry plan exceeds its byte limit",
        ));
    }
    Ok(encoded)
}

fn token(path: &Path, plan: &Plan) -> Result<String> {
    Ok(digest(
        encode(path, &("bulk-task-retry-v1", plan))?.as_bytes(),
    ))
}

fn tag(path: &Path, pending: &Pending, secret: &[u8]) -> Result<String> {
    let body = encode(
        path,
        &(
            "bulk-task-retry-v1",
            pending.version,
            &pending.plan,
            &pending.at,
            &pending.queue_after,
        ),
    )?;
    Ok(hmac_sha256(secret, body.as_bytes()))
}

fn check_approval(path: &Path, command: &str, supplied: &str, approval: &str) -> Result<()> {
    if supplied != approval {
        return Err(journal_error(
            path,
            &format!("bulk retry approval is stale or does not match; preview `{command}` again"),
        ));
    }
    Ok(())
}

fn pending_list(plan: &Plan) -> String {
    let changing = plan
        .targets
        .iter()
        .filter(|target| target.changes())
        .map(Target::public_id)
        .collect::<BTreeSet<_>>();
    let mut listed = BTreeSet::new();
    let unchanged = plan
        .targets
        .iter()
        .map(Target::public_id)
        .filter(|id| !changing.contains(id) && listed.insert(*id))
        .map(|id| format!("`{id}`"))
        .collect::<Vec<_>>();
    if unchanged.is_empty() {
        String::new()
    } else {
        format!(
            "\n\n**Already pending (unchanged):** {}.",
            unchanged.join(", ")
        )
    }
}

fn preview(plan: &Plan, command: &str, approval: String, resuming: bool) -> RecoveryReport {
    let header = if resuming {
        "An interrupted bulk retry is retained. Approving this same plan finishes any remaining writes."
    } else {
        "**Nothing has changed.** Return these tasks to `pending` without accepting their results:"
    };
    let tasks = plan
        .targets
        .iter()
        .filter(|target| target.changes())
        .map(|target| {
            let exact = target.reset.as_ref().map_or_else(String::new, |reset| {
                format!("; reset `{}`", reset.attempt_id)
            });
            format!(
                "- `{}` ({}{exact})",
                target.public_id(),
                status_name(target.status)
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    RecoveryReport::preview(
        format!(
            "{header}\n\n{tasks}{}\n\nCompleted tasks, local files, Git, and prior attempt and decision evidence are preserved. No task starts.",
            pending_list(plan),
        ),
        approval,
        command,
    )
}

fn applied(plan: &Plan) -> RecoveryReport {
    let count = plan
        .targets
        .iter()
        .filter(|target| target.changes())
        .map(Target::public_id)
        .collect::<BTreeSet<_>>()
        .len();
    RecoveryReport::baseline_result(
        format!(
            "Returned {count} task(s) to pending without accepting results. Local files, Git, prior evidence, and the continuous-run ledger were not rolled back."
        ),
        true,
    )
}

#[cfg(test)]
mod tests;
