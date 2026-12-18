//! Operator-approved recovery of a retained run, never an execution entry point.

use super::*;
use crate::file_io::write_new_bytes_atomically;

mod project;
pub(crate) use project::recover_project;
pub(in crate::task_commands) mod retry_all;
pub(crate) use retry_all::recover as recover_all_task_retries;

const ARCHIVES: &str = ".kvist/run-recovery";

fn error(context: &TaskContext, reason: &str) -> KvistError {
    KvistError::RunRecoveryFailed {
        path: context.component_dir.join(LEDGER_PATH),
        reason: reason.to_owned(),
    }
}

#[derive(Serialize)]
pub(crate) struct RecoveryReport {
    state: RecoveryState,
    pub(crate) message: String,
    pub(crate) approval: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    apply_command: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
enum RecoveryState {
    Preview,
    Applied,
    Partial,
    AlreadyApplied,
    AlreadyPending,
    NoRetainedRun,
    NoRetiredAttempts,
    CleanBaseline,
    /// Nothing in the project's batchable scope needed recovery.
    NothingToRecover,
    /// The interactive recovery confirmation was declined; nothing changed.
    Cancelled,
}

impl RecoveryReport {
    pub(crate) fn cancelled(message: String) -> Self {
        Self {
            state: RecoveryState::Cancelled,
            message,
            approval: None,
            apply_command: None,
        }
    }

    pub(in crate::task_commands) fn partial(message: String) -> Self {
        Self {
            state: RecoveryState::Partial,
            message,
            approval: None,
            apply_command: None,
        }
    }

    pub(crate) fn is_partial(&self) -> bool {
        matches!(self.state, RecoveryState::Partial)
    }

    pub(crate) fn is_cancelled(&self) -> bool {
        matches!(self.state, RecoveryState::Cancelled)
    }

    pub(crate) fn approval_token(&self) -> Option<&str> {
        self.approval.as_deref()
    }

    pub(in crate::task_commands) fn preview(
        message: String,
        approval: String,
        command: &str,
    ) -> Self {
        let apply_command = Some(format!("{command} --approve {approval}"));
        Self {
            state: RecoveryState::Preview,
            message,
            approval: Some(approval),
            apply_command,
        }
    }

    pub(in crate::task_commands) fn baseline_result(message: String, applied: bool) -> Self {
        let state = if applied {
            RecoveryState::Applied
        } else {
            RecoveryState::CleanBaseline
        };
        Self {
            state,
            message,
            approval: None,
            apply_command: None,
        }
    }

    pub(in crate::task_commands) fn recorded(message: String, already: bool) -> Self {
        Self {
            state: if already {
                RecoveryState::AlreadyApplied
            } else {
                RecoveryState::Applied
            },
            message,
            approval: None,
            apply_command: None,
        }
    }

    pub(crate) fn markdown(&self) -> String {
        let title = match self.state {
            RecoveryState::Preview => "Recovery preview",
            RecoveryState::Applied => "Recovery applied",
            RecoveryState::Partial => "Recovery incomplete",
            RecoveryState::AlreadyApplied => "Recovery already applied",
            RecoveryState::AlreadyPending => "Already pending",
            RecoveryState::NoRetainedRun => "No retained run",
            RecoveryState::NoRetiredAttempts => "No unmatched attempt journals",
            RecoveryState::CleanBaseline => "Clean baseline",
            RecoveryState::NothingToRecover => "Nothing to recover",
            RecoveryState::Cancelled => "Recovery cancelled",
        };
        let mut body = self.message.clone();
        if let Some(command) = &self.apply_command {
            body.push_str("\n\n**To apply this recovery**, run:\n\n");
            body.push_str(&crate::presentation::fence(command, "sh"));
        }
        crate::presentation::document(title, &body)
    }
}

enum Action {
    Close,
    Finish(Box<PreparedCommit>),
}

pub(crate) fn command(component: &Path) -> String {
    format!(
        "kvist recover {} run",
        decisions::component_argument(component)
    )
}

pub(crate) fn keep_work_command(component: &Path) -> String {
    format!("{} --keep-work", command(component))
}

pub(crate) fn keep_work(
    project_dir: &Path,
    component: &Path,
    approval: Option<&str>,
    page: usize,
    paths_per_page: usize,
) -> Result<RecoveryReport> {
    let context = validate_inspection_context(project_dir, component)?;
    let command = keep_work_command(&context.component_path);
    with_recovery_lock(&context, "run-recovery", &command, approval, |apply| {
        recover_keep_work_page(
            &context,
            apply,
            load_existing_recovery_secret,
            page,
            paths_per_page,
        )
    })
}

#[cfg(test)]
pub(super) fn recover_keep_work(
    context: &TaskContext,
    apply: Option<(&str, &TaskLock)>,
    load_secret: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<RecoveryReport> {
    recover_keep_work_page(context, apply, load_secret, 1, 50)
}

pub(super) fn recover_keep_work_page(
    context: &TaskContext,
    apply: Option<(&str, &TaskLock)>,
    load_secret: impl FnOnce() -> Result<Vec<u8>>,
    page: usize,
    paths_per_page: usize,
) -> Result<RecoveryReport> {
    if page == 0 || !(1..=1000).contains(&paths_per_page) {
        return Err(error(
            context,
            "--page must be positive and --paths-per-page must be between 1 and 1000",
        ));
    }
    validate_directory(&context.component_dir.join(".kvist"))?;
    let path = context.component_dir.join(LEDGER_PATH);
    let Some(original) = read_original(&path)? else {
        return Ok(RecoveryReport {
            state: RecoveryState::NoRetainedRun,
            message: "There is no retained run to replace. Nothing changed.".into(),
            approval: None,
            apply_command: None,
        });
    };
    let secret = load_secret()?;
    let old = decode_ledger(context, &original, &secret)?;
    if old.component != context.component_path || old.pending.is_some() {
        return Err(error(
            context,
            &format!(
                "keep-work requires the authenticated ledger for this component with no prepared checkpoint. Inspect `{}` for the exact prepared checkpoint or use `--archive` on a clean scope.",
                command(&context.component_path)
            ),
        ));
    }
    let (queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
    guard_known_attempt_journals(&context.component_dir, &queue)?;
    ensure_component_attempts_recovered_except(&context.component_dir, &queue, None)?;

    let attempts = attempt_inventory_digest(context)?;
    let inspection = checkpoint::inspect_scope(context)?;
    let scope = inspection.scope;
    let index = inspection.index_digest;
    let anchor = inspection.anchor;
    let effects = effect_digest(context)?;
    let config = crate::config::load(&context.project_dir)?;
    let policy = config.task_run;
    let dirty = inspection.changes;
    let definition = definition_digest(&queue)?;
    let identity = context
        .component_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "identify component for keep-work approval",
            path: context.component_dir.clone(),
            source,
        })?;
    let approval = digest(
        &serde_json::to_vec(&(
            "run-keep-work-v2",
            identity.as_os_str().as_encoded_bytes(),
            digest(&original),
            &queue_digest,
            &attempts,
            &scope,
            &index,
            &anchor,
            &effects,
            &policy,
        ))
        .map_err(|failure| error(context, &failure.to_string()))?,
    );
    let unchanged = || -> Result<bool> {
        Ok(
            read_original(&path)?.as_deref() == Some(original.as_slice())
                && current_queue_digest(&context.component_dir)? == queue_digest
                && attempt_inventory_digest(context)? == attempts
                && checkpoint::head_branch(context)? == anchor
                && checkpoint::capture(context)? == scope
                && checkpoint::index_digest(context, &scope)? == index
                && effect_digest(context)? == effects
                && crate::config::load(&context.project_dir)?.task_run == policy,
        )
    };
    if !unchanged()? {
        return Err(error(
            context,
            "keep-work inputs changed during inspection; refresh the preview",
        ));
    }
    let Some((supplied, lock)) = apply else {
        let pages = dirty.len().div_ceil(paths_per_page).max(1);
        if page > pages {
            return Err(error(
                context,
                &format!(
                    "keep-work preview has {pages} page(s); choose --page between 1 and {pages}"
                ),
            ));
        }
        let command = keep_work_command(&context.component_path);
        let listing = if dirty.is_empty() {
            "No changed checkpoint paths.".to_owned()
        } else {
            let start = (page - 1) * paths_per_page;
            let end = (start + paths_per_page).min(dirty.len());
            let paths = dirty[start..end]
                .iter()
                .map(|path| {
                    format!(
                        "- {} ({})",
                        crate::presentation::literal(&path.path),
                        crate::status::checkpoint_path_state(path.staged, path.worktree)
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            let navigation = if pages > 1 {
                let other = if page < pages { page + 1 } else { page - 1 };
                format!(
                    "\n\nSee another page with `{command} --page {other} --paths-per-page {paths_per_page}`. Approval covers all paths, including those not displayed."
                )
            } else {
                String::new()
            };
            format!(
                "{} changed checkpoint paths ({}–{end}, page {page}/{pages}):\n\n{paths}{navigation}",
                dirty.len(),
                start + 1
            )
        };
        return Ok(RecoveryReport::preview(
            format!(
                "**Nothing has changed.** Review these current files and staged changes before keeping them:\n\n{listing}\n\nArchive the old ledger and install a fresh paused run that keeps the approved commit frequency. If automatic checkpoints are enabled, the listed worktree changes will be eligible for the next checkpoint after completion. Mixed changes may wait for component completion, and overlapping staging must be resolved first. Applying this preview does not edit the listed files, stage changes, alter task status or acceptance, or start work."
            ),
            approval,
            &command,
        ));
    };
    if supplied != approval {
        return Err(error(
            context,
            "keep-work approval is stale; refresh the preview",
        ));
    }
    lock.revalidate()?;
    let automatic = policy.commit != CommitFrequency::Manual;
    let baseline = if automatic && !dirty.is_empty() {
        checkpoint::committed_snapshot(context, &anchor.0, &scope)?
    } else {
        scope.clone()
    };
    let mut active_item = None;
    let mut defer_checkpoints = false;
    if baseline != scope
        && let Some(groups) = checkpoint_groups(&queue.tasks, policy.commit)?
    {
        if groups.len() == 1 {
            active_item = groups.into_keys().next();
        } else if !old.defer_checkpoints
            && old.policy == policy
            && old.definition_digest == definition
            && old.expected_effects == effects
            && old.baseline == baseline
        {
            active_item = old.active_item.filter(|item| groups.contains_key(item));
        }
        defer_checkpoints = active_item.is_none();
    }
    let destination = retain_original(context, &approval, &original)?;
    decisions::ensure_no_pending(&context.component_dir)?;
    lock.revalidate()?;
    if !unchanged()? {
        return Err(error(
            context,
            "keep-work inputs changed; the original active ledger was not replaced",
        ));
    }
    let mut replacement = Ledger {
        version: LEDGER_VERSION,
        component: context.component_path.clone(),
        policy,
        policy_identity: old.policy_identity,
        definition_digest: definition,
        phase: Phase::Paused,
        active_item,
        defer_checkpoints,
        manual_recovery: true,
        completed_items: BTreeSet::new(),
        baseline,
        expected_head: automatic.then_some(anchor.0),
        expected_branch: automatic.then_some(anchor.1),
        checkpoint_recovery: None,
        expected_effects: effects,
        pending: None,
        authentication_tag: String::new(),
    };
    save(context, &mut replacement, &secret)?;
    let argument = decisions::component_argument(&context.component_path);
    Ok(RecoveryReport::baseline_result(
        format!(
            "Archived the old ledger at `{}` and initialized a paused recovery run. No files were staged, no task was accepted, and no work started. Resume with `kvist task run {argument}` at the approved commit frequency.",
            destination.display(),
        ),
        true,
    ))
}

pub(crate) fn attempts_command(component: &Path) -> String {
    format!(
        "kvist recover {} attempts",
        decisions::component_argument(component)
    )
}

pub(crate) fn task_retry_command(component: &Path, task_id: &str) -> String {
    format!(
        "kvist recover {} task {task_id}",
        decisions::component_argument(component)
    )
}

pub(crate) fn recover_task_retry(
    project_dir: &Path,
    component: &Path,
    task_id: &str,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    let context = validate_inspection_context(project_dir, component)?;
    if !crate::task_queue::valid_task_id(task_id) {
        return Err(journal_error(&context.component_dir, "invalid task ID"));
    }
    let command = task_retry_command(&context.component_path, task_id);
    with_recovery_lock(&context, "task-retry", &command, approval, |apply| {
        let queue = read_queue(&context.component_dir)?;
        let phase = public_phase(&context, &queue, task_id)?;
        retry_task(&context, &phase.id, &command, apply)
    })
}

fn retry_task(
    context: &TaskContext,
    task_id: &str,
    command: &str,
    apply: Option<(&str, &TaskLock)>,
) -> Result<RecoveryReport> {
    let (queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
    let task = task_by_id(&queue.tasks, task_id).ok_or_else(|| KvistError::TaskNotFound {
        component: context.component_path.clone(),
        task_id: task_id.to_owned(),
    })?;
    let item = task.public_id();
    let journal_path = existing_attempt_path(&context.component_dir, task_id);
    if task.status == TaskStatus::Completed || task.recovery_state.is_some() {
        return Err(journal_error(
            &journal_path,
            "retry cannot reopen completed work or clear an explicit recovery fence; use the recovery guidance for that state",
        ));
    }
    ensure_other_task_attempts_recovered(&context.component_dir, &queue, task_id)?;
    let journal = read_attempt_journal(&journal_path)?;
    if legacy_trailing_prepared(&journal.events) {
        return Err(journal_error(
            &journal_path,
            "legacy trailing prepared evidence requires separate reconciliation; nothing changed",
        ));
    }
    let journal_digest = journal.digest.clone();
    let mut unresolved = None;
    if journal
        .events
        .iter()
        .any(|event| event.get("schema_version").is_some())
    {
        let secret = load_existing_recovery_secret()?;
        let assessed = assess_attempt_journal(&journal_path, journal, task_id, &secret)?;
        let mut attempts = assessed
            .attempts
            .iter()
            .filter(|(_, attempt)| !attempt.is_fully_recovered(TaskStatus::Pending));
        if let Some((id, _)) = attempts.next() {
            let current = read_attempt_journal(&journal_path)?;
            if attempts.next().is_some() || current.digest != journal_digest {
                return Err(journal_error(
                    &journal_path,
                    "multiple unresolved attempts or changing evidence require explicit reconciliation",
                ));
            }
            validate_finalization_identity(&journal_path, &current, task_id, id)?;
            unresolved = Some(id.clone());
        }
    }
    if task.status == TaskStatus::Pending && unresolved.is_none() {
        return Ok(RecoveryReport {
            state: RecoveryState::AlreadyPending,
            message: format!("Task `{item}` is already pending. Nothing changed."),
            approval: None,
            apply_command: None,
        });
    }
    let identity = context
        .component_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "identify component for task retry approval",
            path: context.component_dir.clone(),
            source,
        })?;
    let approval = digest(
        &serde_json::to_vec(&(
            "task-retry-v1",
            identity.as_os_str().as_encoded_bytes(),
            task_id,
            &queue_digest,
            &journal_digest,
            &unresolved,
        ))
        .map_err(|failure| journal_error(&journal_path, &failure.to_string()))?,
    );
    let argument = decisions::component_argument(&context.component_path);
    let Some((supplied, lock)) = apply else {
        let selected = unresolved.as_deref().map_or_else(String::new, |id| {
            format!(" Disposition the unresolved attempt `{id}` without accepting it.")
        });
        return Ok(RecoveryReport::preview(
            format!(
                "**Nothing has changed.** Return `{item}` from `{}` to `pending` without accepting its result.{selected}\n\nNo local files, commits or prior evidence will be rolled back. If a clean source/test baseline is needed, preserve and set aside known drafts before execution. No task will start. A separately blocked run can be inspected with `{}`.",
                status_name(task.status),
                keep_work_command(&context.component_path),
            ),
            approval,
            command,
        ));
    };
    if supplied != approval {
        return Err(journal_error(
            &journal_path,
            "task retry approval is stale; refresh the preview",
        ));
    }
    lock.revalidate()?;
    if current_queue_digest(&context.component_dir)? != queue_digest
        || read_attempt_journal(&journal_path)?.digest != journal_digest
    {
        return Err(journal_error(
            &journal_path,
            "queue or evidence changed; refresh the preview",
        ));
    }
    let timestamp = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    if let Some(id) = unresolved {
        reset_attempt_locked(context, lock, task_id, &id, &timestamp, false)?;
    } else {
        transition_locked(
            context,
            lock,
            task_id,
            TaskStatus::Pending,
            None,
            &timestamp,
            None,
        )?;
    }
    Ok(RecoveryReport::baseline_result(
        format!(
            "Task `{item}` is pending again. No source, tests, commits or prior evidence were rolled back. Use `kvist status {argument}` to check admission before retrying."
        ),
        true,
    ))
}

pub(crate) fn recover_retired_attempts(
    project_dir: &Path,
    component: &Path,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    let context = validate_inspection_context(project_dir, component)?;
    let command = attempts_command(&context.component_path);
    with_recovery_lock(&context, "attempt-archive", &command, approval, |apply| {
        archive_retired_attempts(&context, &command, apply)
    })
}

fn archive_retired_attempts(
    context: &TaskContext,
    archive_command: &str,
    apply: Option<(&str, &TaskLock)>,
) -> Result<RecoveryReport> {
    use nix::fcntl::{RenameFlags, renameat2};
    use std::fs::OpenOptions;
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::OpenOptionsExt;

    let (queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
    decisions::ensure_no_pending(&context.component_dir)?;
    let paths = unmatched_attempt_journals(&context.component_dir, &queue)?;
    if paths.is_empty() {
        return Ok(RecoveryReport {
            state: RecoveryState::NoRetiredAttempts,
            message: "No unmatched attempt journals remain. No task or ledger changed.".into(),
            approval: None,
            apply_command: None,
        });
    }
    if paths.len() > 64 {
        return Err(error(
            context,
            "more than 64 unmatched journals require manual inspection",
        ));
    }
    let evidence = |path: &Path| -> Result<Vec<u8>> {
        let meta = fs::symlink_metadata(path).map_err(|source| KvistError::Io {
            operation: "inspect retired attempt journal",
            path: path.to_owned(),
            source,
        })?;
        if !meta.is_file() || is_link_like(&meta) {
            return Err(journal_error(
                path,
                "retired evidence must be a regular, non-link file",
            ));
        }
        read_bounded_regular_file(path, &meta, MAX_ATTEMPT_JOURNAL_BYTES)
    };
    let mut journals = Vec::new();
    for path in &paths {
        let Some(id) = path.file_stem().and_then(|id| id.to_str()).filter(|id| {
            path.extension().is_some_and(|ext| ext == "jsonl")
                && crate::task_queue::valid_task_id(id)
        }) else {
            return Err(journal_error(
                path,
                "not a journal named for a valid removed task",
            ));
        };
        journals.push((id.to_owned(), digest(&evidence(path)?)));
    }
    let scope = checkpoint::capture(context)?;
    let anchor = checkpoint::head_branch(context)?;
    validate_directory(&context.component_dir.join(".kvist"))?;
    let ledger = || {
        read_original(&context.component_dir.join(LEDGER_PATH))
            .map(|bytes| bytes.map(|bytes| digest(&bytes)))
    };
    let retained_run = ledger()?;
    let identity = context
        .component_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "identify component for attempt archive",
            path: context.component_dir.clone(),
            source,
        })?;
    let token = digest(
        &serde_json::to_vec(&(
            "retired-attempt-archive-v1",
            identity.as_os_str().as_encoded_bytes(),
            &queue_digest,
            &journals,
            &scope,
            &anchor,
            &retained_run,
        ))
        .map_err(|failure| error(context, &failure.to_string()))?,
    );
    let listing = journals
        .iter()
        .map(|(id, digest)| format!("- `{id}.jsonl`: `{digest}`"))
        .collect::<Vec<_>>()
        .join("\n");
    let directory = context.component_dir.join(ARCHIVES);
    let run = command(&context.component_path);
    let Some((supplied, lock)) = apply else {
        return Ok(RecoveryReport::preview(
            format!(
                "**Nothing has changed.** Review the original journals in `.kvist-attempts` and reconcile any intended or uncertain source/test effects before approval.\n\n{listing}\n\nArchive only these exact bytes under `{}`. Effects remain unknown; this does not assert completion, clear a live task, or change the queue, Git, or retained run. After archival, preview `{run}` separately.",
                directory.display()
            ),
            token,
            archive_command,
        ));
    };
    if supplied != token {
        return Err(error(
            context,
            "retired attempt archive approval is stale; refresh the preview",
        ));
    }
    lock.revalidate()?;
    checked_directory(&context.component_dir.join(".kvist"))?;
    checked_directory(&directory)?;
    let open_dir = |path: &Path| {
        OpenOptions::new()
            .read(true)
            .custom_flags(nix::libc::O_DIRECTORY | nix::libc::O_NOFOLLOW)
            .open(path)
            .map_err(|source| KvistError::Io {
                operation: "open attempt archive directory",
                path: path.to_owned(),
                source,
            })
    };
    let source_dir = open_dir(&context.component_dir.join(".kvist-attempts"))?;
    let archive_dir = open_dir(&directory)?;
    if current_queue_digest(&context.component_dir)? != queue_digest
        || unmatched_attempt_journals(&context.component_dir, &queue)? != paths
        || checkpoint::head_branch(context)? != anchor
        || checkpoint::capture(context)? != scope
        || ledger()? != retained_run
    {
        return Err(error(
            context,
            "archive inputs changed during inspection; refresh the preview",
        ));
    }
    for (path, (id, expected)) in paths.iter().zip(&journals) {
        lock.revalidate()?;
        let name = format!("{id}.jsonl");
        let source = PathBuf::from(format!("/proc/self/fd/{}", source_dir.as_raw_fd())).join(&name);
        if digest(&evidence(&source)?) != *expected {
            return Err(journal_error(
                path,
                "journal changed; refresh the preview for remaining journals",
            ));
        }
        let archive = format!(
            "{id}.{}.attempt.jsonl",
            expected.trim_start_matches("sha256:")
        );
        renameat2(
            &source_dir,
            name.as_str(),
            &archive_dir,
            archive.as_str(),
            RenameFlags::RENAME_NOREPLACE,
        )
        .map_err(|source| KvistError::Io {
            operation: "archive exact retired task journal without replacement",
            path: path.clone(),
            source: source.into(),
        })?;
        for dir in [&archive_dir, &source_dir] {
            dir.sync_all().map_err(|source| KvistError::Io {
                operation: "synchronize retired attempt archive after moving evidence",
                path: path.clone(),
                source,
            })?;
        }
        let archived =
            PathBuf::from(format!("/proc/self/fd/{}", archive_dir.as_raw_fd())).join(archive);
        if digest(&evidence(&archived)?) != *expected {
            return Err(journal_error(
                &directory,
                "journal changed during archival; inspect the retained archive before continuing",
            ));
        }
    }
    Ok(RecoveryReport {
        state: RecoveryState::Applied,
        message: format!(
            "Archived {} retired journal(s) under `{}`. Effects remain unknown. No task, queue or Git state changed. Preview `{run}` separately.",
            journals.len(),
            directory.display()
        ),
        approval: None,
        apply_command: None,
    })
}

pub(crate) fn recover_run(
    project_dir: &Path,
    component: &Path,
    archive: bool,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    let context = validate_inspection_context(project_dir, component)?;
    let command = command(&context.component_path);
    with_recovery_lock(&context, "run-recovery", &command, approval, |apply| {
        recover(&context, archive, apply, load_existing_recovery_secret)
    })
}

pub(in crate::task_commands) fn with_recovery_lock(
    context: &TaskContext,
    operation: &str,
    command: &str,
    approval: Option<&str>,
    action: impl FnOnce(Option<(&str, &TaskLock)>) -> Result<RecoveryReport>,
) -> Result<RecoveryReport> {
    if let Some(approval) = approval {
        if approval.strip_prefix("sha256:").is_none_or(|hex| {
            hex.len() != 64
                || !hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        }) {
            return Err(KvistError::VcsCommitFailed {
                reason: format!("expected the exact sha256 approval from `{command}`"),
            });
        }
        let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
        let lock = if operation == retry_all::OPERATION {
            TaskLock::for_retry_batch(context, operation, &at)?
        } else {
            TaskLock::for_context(context, operation, &at)?
        };
        let result = action(Some((approval, &lock)));
        let released = lock.release();
        return result.and_then(|report| released.map(|()| report));
    }
    let lock = TaskLock::resolve_lock_path(&context.project_dir, &context.component_dir, false)?;
    match fs::symlink_metadata(&lock) {
        Ok(_) => {
            let snapshot = read_task_lock(&lock)?;
            let hint = if lock_owner_appears_live(&snapshot.contents) {
                "Wait for the owner to finish or cancel it through its normal controls."
            } else {
                "Inspect the owner and attempts; use `kvist task unlock` only for a confirmed stale lock."
            };
            return Err(KvistError::VcsCommitFailed {
                reason: format!(
                    "component operation lock is held at {}. {hint} Retry `{command}`.",
                    lock.display()
                ),
            });
        }
        Err(source) if source.kind() == io::ErrorKind::NotFound => {}
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect recovery lock",
                path: lock,
                source,
            });
        }
    }
    action(None)
}

pub(in crate::task_commands) fn require_no_retained_run(context: &TaskContext) -> Result<()> {
    validate_directory(&context.component_dir.join(".kvist"))?;
    let path = context.component_dir.join(LEDGER_PATH);
    match fs::symlink_metadata(&path) {
        Ok(_) => Err(error(
            context,
            &format!(
                "baseline recovery cannot modify staging during a retained run. Inspect `{}` first.",
                command(&context.component_path)
            ),
        )),
        Err(source) if source.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(KvistError::Io {
            operation: "inspect retained run",
            path,
            source,
        }),
    }
}

pub(in crate::task_commands) fn validate_directory(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !is_link_like(&meta) => Ok(()),
        Ok(_) => Err(journal_error(
            path,
            "recovery requires a real directory; inspect or quarantine the obstructing path before retrying",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(source) => Err(KvistError::Io {
            operation: "inspect recovery directory",
            path: path.to_owned(),
            source,
        }),
    }
}

fn read_original(path: &Path) -> Result<Option<Vec<u8>>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_link_like(&meta) => {
            read_bounded_regular_file(path, &meta, MAX_LEDGER_BYTES).map(Some)
        }
        Ok(_) => Err(journal_error(
            path,
            "not a regular ledger; preserve the obstructing object and inspect `kvist repair --clean-slate` for backed-up quarantine",
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(KvistError::Io {
            operation: "inspect retained run",
            path: path.to_owned(),
            source,
        }),
    }
}

fn archive_path(context: &TaskContext, token: &str) -> PathBuf {
    context
        .component_dir
        .join(ARCHIVES)
        .join(format!("{}.ledger", token.trim_start_matches("sha256:")))
}

fn retain_original(context: &TaskContext, approval: &str, original: &[u8]) -> Result<PathBuf> {
    validate_directory(&context.component_dir.join(".kvist"))?;
    let directory = context.component_dir.join(ARCHIVES);
    checked_directory(&directory)?;
    let destination = archive_path(context, approval);
    match read_original(&destination)? {
        Some(retained) if retained == original => {}
        Some(_) => {
            return Err(journal_error(
                &destination,
                "recovery archive already exists with different bytes",
            ));
        }
        None => write_new_bytes_atomically(&destination, original)?,
    }
    sync_directory(&directory)?;
    Ok(destination)
}

fn require_clean_scope(context: &TaskContext, command: &str) -> Result<()> {
    let dirty = checkpoint::inspect_changes(context)?;
    if dirty.is_empty() {
        return Ok(());
    }
    let paths = dirty
        .iter()
        .take(12)
        .map(|p| crate::presentation::literal(&p.path))
        .collect::<Vec<_>>()
        .join(", ");
    Err(error(
        context,
        &format!(
            "cannot close the run with {} staged, modified, or untracked checkpoint path(s): {paths}. To keep the current files in a replacement run, preview `{}` (authenticated run with no prepared checkpoint). For a clean restart, preserve or commit the intended changes, then retry `{command}`. To retry one failed task without accepting its result, preview `kvist recover {} task TASK_ID`. Nothing was discarded.",
            dirty.len(),
            keep_work_command(&context.component_path),
            decisions::component_argument(&context.component_path),
        ),
    ))
}

pub(super) fn recover(
    context: &TaskContext,
    archive: bool,
    apply: Option<(&str, &TaskLock)>,
    load_secret: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<RecoveryReport> {
    let component = &context.component_path;
    let argument = decisions::component_argument(component);
    let status_command = format!("kvist status {argument}");
    let command = format!(
        "{}{}",
        command(component),
        if archive { " --archive" } else { "" }
    );
    for path in [
        context.component_dir.join(".kvist"),
        context.component_dir.join(ARCHIVES),
    ] {
        validate_directory(&path)?;
    }
    let path = context.component_dir.join(LEDGER_PATH);
    let Some(original) = read_original(&path)? else {
        let (state, message) = if let Some((token, _)) = apply {
            let retained = archive_path(context, token);
            if read_original(&retained)?.is_none() {
                return Err(error(
                    context,
                    "no active run or archive for that approval; inspect again",
                ));
            }
            sync_directory(&context.component_dir.join(".kvist"))?;
            (
                RecoveryState::AlreadyApplied,
                format!(
                    "No active run ledger remains. Archive: `{}`.\n\nUse `{status_command}` to check for other execution blockers.",
                    retained.display()
                ),
            )
        } else {
            (
                RecoveryState::NoRetainedRun,
                format!(
                    "There is no active run ledger to recover. Use `{status_command}` to check for other execution blockers."
                ),
            )
        };
        return Ok(RecoveryReport {
            state,
            message,
            approval: None,
            apply_command: None,
        });
    };

    let (queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
    guard_known_attempt_journals(&context.component_dir, &queue)?;
    ensure_component_attempts_recovered_except(&context.component_dir, &queue, None)?;
    let attempts = attempt_inventory_digest(context)?;
    let authenticated = load_secret()
        .and_then(|secret| decode_ledger(context, &original, &secret))
        .and_then(|ledger| {
            if ledger.component != *component {
                return Err(error(
                    context,
                    "retained ledger belongs to a different component",
                ));
            }
            Ok(ledger)
        });
    let description = match &authenticated {
        Ok(ledger) => format!(
            "Retained phase: `{:?}`. Checkpoint group: {}. Task definitions: {}. Prepared checkpoint: {}.",
            ledger.phase,
            ledger
                .active_item
                .as_deref()
                .map_or_else(|| "none".into(), crate::presentation::literal),
            if ledger.definition_digest == definition_digest(&queue)? {
                "unchanged"
            } else {
                "changed"
            },
            ledger
                .pending
                .as_ref()
                .map_or("none", |pending| pending.commit_id.as_str()),
        ),
        Err(failure) if !archive => {
            return Err(error(
                context,
                &format!(
                    "{failure}. If the scope is clean and attempts are reconciled, inspect `{command} --archive` to preserve the original bytes without trusting them."
                ),
            ));
        }
        Err(failure) => format!(
            "Retained ledger cannot be trusted: {failure}. Its bytes will be kept as evidence only."
        ),
    };
    let strict_archive = archive
        && crate::config::load(&context.project_dir)?
            .task_run
            .require_clean_checkout;
    let require_clean = || {
        if strict_archive {
            checkpoint::shelves::require_clean_checkout(context)
        } else {
            require_clean_scope(context, &command)
        }
    };

    let (head, branch) = checkpoint::head_branch(context)?;
    let scope = checkpoint::capture(context)?;
    let action = if let Some(prepared) = authenticated
        .ok()
        .and_then(|l| l.pending)
        .filter(|_| !archive)
    {
        if let Err(failure) = checkpoint::inspect_prepared(context, &prepared) {
            return Err(error(
                context,
                &format!(
                    "{failure}. Restore the exact prepared scope without discarding changes, or review and preserve the changes separately, then inspect `{command} --archive`."
                ),
            ));
        }
        Action::Finish(Box::new(prepared))
    } else {
        require_clean()?;
        Action::Close
    };

    if checkpoint::head_branch(context)? != (head.clone(), branch.clone())
        || checkpoint::capture(context)? != scope
        || current_queue_digest(&context.component_dir)? != queue_digest
        || attempt_inventory_digest(context)? != attempts
    {
        return Err(error(
            context,
            "recovery inputs changed during inspection; refresh the preview",
        ));
    }
    let (operation, anchor, detail) = match &action {
        Action::Close => (
            "close",
            head.as_str(),
            "Archive the old run and leave the worktree and Git unchanged.".to_owned(),
        ),
        // The exact commit may already be HEAD if publication was interrupted.
        Action::Finish(prepared) => (
            "finish",
            prepared.expected_head.as_str(),
            format!(
                "Finish or recognize exact checkpoint `{}`, then archive the run. No new commit is created.",
                prepared.commit_id
            ),
        ),
    };
    let canonical = context
        .component_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "identify component for recovery approval",
            path: context.component_dir.clone(),
            source,
        })?;
    let plan = serde_json::to_vec(&(
        if strict_archive {
            "strict-run-archive-v1"
        } else {
            "run-recovery-v1"
        },
        canonical.as_os_str().as_encoded_bytes(),
        archive,
        operation,
        digest(&original),
        &queue_digest,
        &attempts,
        &branch,
        anchor,
        &scope,
    ))
    .map_err(|failure| error(context, &failure.to_string()))?;
    let approval = digest(&plan);
    let Some((supplied, lock)) = apply else {
        return Ok(RecoveryReport::preview(
            format!(
                "**Nothing has changed.** Review the proposed recovery before applying it.\n\n{description}\n\n{detail}\n\nTasks, attempt records and acceptance stay unchanged. No task will start."
            ),
            approval,
            &command,
        ));
    };
    if supplied != approval {
        return Err(error(
            context,
            &format!(
                "recovery approval is stale or does not match; rerun `{command}` and review the current preview"
            ),
        ));
    }
    lock.revalidate()?;
    let destination = retain_original(context, &approval, &original)?;
    validate_directory(&context.component_dir.join(".kvist"))?;
    if read_original(&path)?.as_deref() != Some(original.as_slice()) {
        return Err(error(
            context,
            "active ledger changed during recovery; inspect the retained archive and refresh",
        ));
    }
    match action {
        Action::Finish(prepared) => {
            checkpoint::finish(context, &prepared)?;
        }
        Action::Close => {
            require_clean()?;
            if strict_archive && checkpoint::capture(context)? != scope {
                return Err(error(
                    context,
                    "checkpoint evidence changed during recovery; refresh the preview",
                ));
            }
            if checkpoint::head_branch(context)? != (head, branch) {
                return Err(error(
                    context,
                    "HEAD or branch changed during recovery; refresh the preview",
                ));
            }
        }
    }
    lock.revalidate()?;
    validate_directory(&context.component_dir.join(".kvist"))?;
    if read_original(&path)?.as_deref() != Some(original.as_slice())
        || current_queue_digest(&context.component_dir)? != queue_digest
        || attempt_inventory_digest(context)? != attempts
    {
        return Err(error(
            context,
            "ledger or attempt inputs changed during recovery; the active ledger was not removed",
        ));
    }
    fs::remove_file(&path).map_err(|source| KvistError::Io {
        operation: "close the archived continuous run",
        path,
        source,
    })?;
    sync_directory(&context.component_dir.join(".kvist"))?;
    Ok(RecoveryReport {
        state: RecoveryState::Applied,
        message: format!(
            "Closed the retained run. Original ledger: `{}`. No task started.\n\nUse `{status_command}` to check for remaining blockers, then `kvist task run {argument}` when ready.",
            destination.display(),
        ),
        approval: None,
        apply_command: None,
    })
}

fn attempt_inventory_digest(context: &TaskContext) -> Result<String> {
    digest_scope_with_budget(
        &context.component_dir.join(".kvist-attempts"),
        false,
        ScopeHashBudget {
            max_file_bytes: MAX_ATTEMPT_JOURNAL_BYTES,
            max_material_bytes: MAX_ATTEMPT_INVENTORY_BYTES,
            ..ScopeHashBudget::default()
        },
    )
    .map_err(|failure| {
        error(
            context,
            &format!("cannot bind retained attempt history: {failure}"),
        )
    })
}

#[cfg(test)]
#[test]
fn recovery_inventory_binds_large_journals_without_widening_source_bounds() {
    let root = tempfile::tempdir().unwrap();
    let context = TaskContext {
        component_dir: root.path().to_owned(),
        project_dir: root.path().to_owned(),
        component_path: ".".into(),
    };
    let path = attempt_path(&context.component_dir, "previous").unwrap();
    let payload = "x".repeat(MAX_SCOPE_FILE_BYTES as usize);
    let record = |phase| serde_json::json!({"phase": phase, "stdout": payload}).to_string();
    fs::write(&path, record("before")).unwrap();
    assert!(digest_path_tree(&path).is_err());
    let before = attempt_inventory_digest(&context).unwrap();
    fs::write(&path, record("edited")).unwrap();
    assert_ne!(attempt_inventory_digest(&context).unwrap(), before);
    OpenOptions::new()
        .write(true)
        .open(&path)
        .unwrap()
        .set_len(MAX_ATTEMPT_JOURNAL_BYTES + 1)
        .unwrap();
    assert!(attempt_inventory_digest(&context).is_err());
}
