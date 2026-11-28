//! Operator-approved recovery of a retained run, never an execution entry point.

use super::*;
use crate::file_io::write_new_bytes_atomically;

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
    AlreadyApplied,
    NoRetainedRun,
    NoRetiredAttempts,
    CleanBaseline,
}

impl RecoveryReport {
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

    pub(crate) fn markdown(&self) -> String {
        let title = match self.state {
            RecoveryState::Preview => "Recovery preview",
            RecoveryState::Applied => "Recovery applied",
            RecoveryState::AlreadyApplied => "Recovery already applied",
            RecoveryState::NoRetainedRun => "No retained run",
            RecoveryState::NoRetiredAttempts => "No unmatched attempt journals",
            RecoveryState::CleanBaseline => "Clean baseline",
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

pub(crate) fn attempts_command(component: &Path) -> String {
    format!(
        "kvist recover {} attempts",
        decisions::component_argument(component)
    )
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
        let lock = TaskLock::for_context(context, operation, &at)?;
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

fn validate_directory(path: &Path) -> Result<()> {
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
            "cannot close the run with {} staged, modified, or untracked checkpoint path(s): {paths}. Review staged changes with `git diff --cached`, unstaged changes with `git diff`, and untracked files directly. Preserve or commit the intended changes, then retry `{command}`. Nothing was discarded.",
            dirty.len(),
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
    let attempts = digest_path_tree(&context.component_dir.join(".kvist-attempts"))?;
    guard_known_attempt_journals(&context.component_dir, &queue)?;
    ensure_component_attempts_recovered_except(&context.component_dir, &queue, None)?;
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
        require_clean_scope(context, &command)?;
        Action::Close
    };

    if checkpoint::head_branch(context)? != (head.clone(), branch.clone())
        || checkpoint::capture(context)? != scope
        || current_queue_digest(&context.component_dir)? != queue_digest
        || digest_path_tree(&context.component_dir.join(".kvist-attempts"))? != attempts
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
        "run-recovery-v1",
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
    let destination = archive_path(context, &approval);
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
    validate_directory(&context.component_dir.join(".kvist"))?;
    let directory = context.component_dir.join(ARCHIVES);
    checked_directory(&directory)?;
    match read_original(&destination)? {
        Some(retained) if retained == original => {}
        Some(_) => {
            return Err(journal_error(
                &destination,
                "recovery archive already exists with different bytes",
            ));
        }
        None => write_new_bytes_atomically(&destination, &original)?,
    }
    sync_directory(&directory)?;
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
            require_clean_scope(context, &command)?;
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
        || digest_path_tree(&context.component_dir.join(".kvist-attempts"))? != attempts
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
