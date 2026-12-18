//! Project-wide batch recovery: `kvist recover --all`.
//!
//! One command prepares, and one exact approval applies, every ordinary
//! project recovery that is safe to run in a batch:
//!
//! - the component's retained continuous run (finish a prepared checkpoint or
//!   archive an authenticated, reconciled run), and
//! - every unfinished task returned to `pending` (ready) without accepting
//!   results, rolling back files, or starting work.
//!
//! The combined plan is bound by a single approval token over the canonical
//! project path and the exact per-component run/task tokens, so the batch can
//! only apply the plan that was displayed. Components that need a scoped,
//! manual reconciliation (a held lock, a fenced task, keep-work, a held
//! contract fixture, an interrupted batch) are reported separately with their
//! exact command and are never changed.

use super::*;
use super::{RecoveryReport, RecoveryState, recover_run, retry_all};
use crate::project_state::{self, ProjectState};

use std::{collections::BTreeMap, fmt::Write as _};

const COMMAND: &str = "kvist recover --all";

/// One batchable recovery step, per component and per recovery kind.
#[derive(Clone)]
struct Step {
    component: PathBuf,
    label: String,
    /// Exact approval token for the retained-run preview, if one was produced.
    run: Option<String>,
    /// Human-facing retained-run preview text.
    run_message: Option<String>,
    /// Exact approval token for the task-to-ready preview, if one was produced.
    task: Option<String>,
    /// Human-facing task-to-ready preview text.
    task_message: Option<String>,
}

impl Step {
    fn any(&self) -> bool {
        self.run.is_some() || self.task.is_some()
    }
}

pub(crate) fn recover_project(
    project_dir: &Path,
    approval: Option<&str>,
) -> Result<RecoveryReport> {
    recover_project_with(project_dir, approval, recover_run, retry_all::recover)
}

fn recover_project_with(
    project_dir: &Path,
    approval: Option<&str>,
    recover_run_component: impl Fn(&Path, &Path, bool, Option<&str>) -> Result<RecoveryReport>,
    recover_task_component: impl Fn(&Path, &Path, Option<&str>) -> Result<RecoveryReport>,
) -> Result<RecoveryReport> {
    let canonical = project_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "identify project for recovery approval",
            path: project_dir.to_path_buf(),
            source,
        })?;
    let inspection = project_state::inspect_artifacts(project_dir)?;
    if inspection.state != ProjectState::Current {
        return Err(KvistError::TaskProjectNotCurrent {
            project_dir: project_dir.to_path_buf(),
            state: inspection.state.name().to_owned(),
        });
    }

    let mut steps: BTreeMap<PathBuf, Step> = BTreeMap::new();
    let mut skipped: Vec<String> = Vec::new();
    let mut released_locks: Vec<String> = Vec::new();

    for (component, directory) in crate::context::task_directories(&inspection)? {
        let label = decisions::component_argument(&component);
        let step = steps.entry(component.clone()).or_insert(Step {
            component: component.clone(),
            label: label.clone(),
            run: None,
            run_message: None,
            task: None,
            task_message: None,
        });

        // A dead owner's operation lock is garbage that blocks this component's
        // recovery. Release it (the same quarantine-and-revalidate path `kvist
        // locks clean` uses; a lock that becomes live is never removed) so the
        // run/task previews below can compute. A live lock is left alone.
        if let Ok(context) = validate_inspection_context(project_dir, &component)
            && let Ok(lock_path) = TaskLock::task_lock_path(&context)
            && fs::symlink_metadata(&lock_path).is_ok()
        {
            match TaskLock::remove_stale_lock_for_clean(&lock_path) {
                Ok(true) => released_locks.push(format!(
                    "- `{label}`: released a stale operation lock (its owner is no longer running)"
                )),
                Ok(false) => {}
                Err(error) => skipped.push(format!(
                    "- `{label}`: could not inspect the operation lock: {}",
                    crate::presentation::literal(&error.to_string())
                )),
            }
        }

        // Retained continuous run: only when a ledger is present.
        let ledger = directory.join(LEDGER_PATH);
        match fs::symlink_metadata(&ledger) {
            Ok(_) => {}
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => {
                skipped.push(format!("- `{label}`: cannot inspect retained run: {error}"));
                continue;
            }
        }
        match recover_run_component(project_dir, &component, false, None) {
            Ok(report) => {
                if let Some(token) = report.approval {
                    step.run = Some(token);
                    step.run_message = Some(report.message);
                }
            }
            Err(error) => {
                skipped.push(format!(
                    "- `{label}`: retained run: {}",
                    crate::presentation::literal(&error.to_string())
                ));
            }
        }

        // Unfinished tasks -> ready (pending), across the whole component.
        match recover_task_component(project_dir, &component, None) {
            Ok(report) => {
                if let Some(token) = report.approval {
                    step.task = Some(token);
                    step.task_message = Some(report.message);
                }
            }
            Err(error) => {
                skipped.push(format!(
                    "- `{label}`: task reset: {}",
                    crate::presentation::literal(&error.to_string())
                ));
            }
        }

        if !step.any() {
            steps.remove(&component);
        }
    }

    let plan_steps: Vec<&Step> = steps.values().collect();

    let encode_error = |source: serde_json::Error| KvistError::VcsCommitFailed {
        reason: format!("cannot encode project recovery plan: {source}"),
    };
    let plan = serde_json::to_vec(&(
        "project-recovery-v2",
        canonical.as_os_str().as_encoded_bytes(),
        plan_steps
            .iter()
            .map(|step| {
                (
                    step.component.as_os_str().as_encoded_bytes(),
                    step.run.clone(),
                    step.task.clone(),
                )
            })
            .collect::<Vec<_>>(),
    ))
    .map_err(encode_error)?;
    let token = digest(&plan);

    if let Some(approval) = approval {
        if approval != token || plan_steps.is_empty() {
            return Err(KvistError::VcsCommitFailed {
                reason: format!("project recovery approval does not match; rerun `{COMMAND}`"),
            });
        }
        let mut results = Vec::new();
        let mut partial = false;
        for step in &plan_steps {
            let mut section = format!("### `{}`\n", step.label);

            if let Some(rtoken) = &step.run {
                match recover_run_component(project_dir, &step.component, false, Some(rtoken)) {
                    Ok(report) => {
                        partial |= report.is_partial();
                        let _ = writeln!(section, "\n**Retained run:**\n\n{}", report.message);
                    }
                    Err(error) => {
                        partial = true;
                        let _ = writeln!(
                            section,
                            "\n**Retained run \u{2014} could not apply:** {}",
                            crate::presentation::literal(&error.to_string())
                        );
                    }
                }
            }
            if let Some(ttoken) = &step.task {
                match recover_task_component(project_dir, &step.component, Some(ttoken)) {
                    Ok(report) => {
                        partial |= report.is_partial();
                        let _ = writeln!(section, "\n**Tasks to ready:**\n\n{}", report.message);
                    }
                    Err(error) => {
                        partial = true;
                        let _ = writeln!(
                            section,
                            "\n**Tasks to ready \u{2014} could not apply:** {}",
                            crate::presentation::literal(&error.to_string())
                        );
                    }
                }
            }
            results.push(section);
        }
        let message = format!(
            "{}{}{}No task was started or accepted.",
            render_released(&released_locks),
            results.join("\n\n"),
            render_skipped(&skipped),
        );
        return Ok(if partial {
            RecoveryReport::partial(message)
        } else {
            RecoveryReport::baseline_result(message, true)
        });
    }

    if plan_steps.is_empty() {
        return Ok(RecoveryReport {
            state: RecoveryState::NothingToRecover,
            message: format!(
                "{}No retained run or unfinished task needs recovery in this batch.{}",
                render_released(&released_locks),
                render_skipped(&skipped)
            ),
            approval: None,
            apply_command: None,
        });
    }

    let mut previews = String::new();
    previews.push_str("**Nothing has changed.** This batch will:\n\n");
    previews.push_str(
        "\u{2022} reconcile each component's retained continuous run (when one is retained);\n",
    );
    previews.push_str(
        "\u{2022} return every unfinished task in each affected component to `pending` (ready), \
         without accepting results, rolling back files, or starting work.\n\n",
    );
    previews.push_str("Components with nothing to recover are not changed.\n\n");
    let locks = render_released(&released_locks);
    for step in &plan_steps {
        previews.push_str(&format!("### `{}`\n", step.label));
        if let Some(message) = &step.run_message {
            previews.push_str("\n**Retained run:**\n\n");
            previews.push_str(message);
            previews.push('\n');
        }
        if let Some(message) = &step.task_message {
            previews.push_str("\n**Tasks to ready:**\n\n");
            previews.push_str(message);
            previews.push('\n');
        }
    }
    Ok(RecoveryReport::preview(
        format!("{locks}{previews}{}", render_skipped(&skipped)),
        token,
        COMMAND,
    ))
}

fn render_released(released: &[String]) -> String {
    if released.is_empty() {
        String::new()
    } else {
        format!(
            "**Stale locks released (their owner is no longer running):**\n\n{}\n\n",
            released.join("\n")
        )
    }
}

fn render_skipped(skipped: &[String]) -> String {
    if skipped.is_empty() {
        String::new()
    } else {
        format!("\n\n**Needs separate recovery:**\n\n{}", skipped.join("\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_commands::continuous::tests::recovery_fixture;
    use crate::task_queue::{TaskStatus, parse, serialize};

    /// The run step used by these tests authenticates the fixture ledger with
    /// the known fixture secret (the batch itself never supplies secrets).
    fn fixture_run_component(
        project: &Path,
        component: &Path,
        archive: bool,
        approval: Option<&str>,
    ) -> Result<RecoveryReport> {
        let secret = b"recovery fixture";
        let context = validate_inspection_context(project, component)?;
        with_recovery_lock(&context, "run-recovery", COMMAND, approval, |apply| {
            recover(&context, archive, apply, || Ok(secret.to_vec()))
        })
    }

    /// Seeds two unfinished (blocked) tasks into the fixture queue, commits
    /// them, and rebinds the retained run to the new queue so that the
    /// ordinary retained-run recovery can be previewed as well.
    fn seed_unfinished_tasks(
        project: &Path,
        context: &TaskContext,
        ledger: &mut Ledger,
    ) -> Result<Vec<String>> {
        fs::create_dir_all(context.component_dir.join(".kvist-attempts")).map_err(|source| {
            KvistError::Io {
                operation: "create fixture attempt directory",
                path: context.component_dir.clone(),
                source,
            }
        })?;
        let queue_path = context.component_dir.join("TODOS.yaml");
        let mut queue = parse(include_str!("../../../../TODOS.yaml")).map_err(|error| {
            KvistError::TaskQueueUnavailable {
                path: context.component_dir.to_path_buf(),
                reason: format!("fixture queue: {error}"),
            }
        })?;
        queue.tasks.truncate(2);
        for task in &mut queue.tasks {
            task.item = None;
            task.status = TaskStatus::Blocked;
            task.blocked_reason = Some("fixture blocker".to_owned());
            task.timestamps.completed_at = None;
        }
        let before = serialize(&queue).map_err(|error| KvistError::TaskQueueUnavailable {
            path: context.component_dir.to_path_buf(),
            reason: format!("fixture queue: {error}"),
        })?;
        fs::write(&queue_path, before).map_err(|source| KvistError::Io {
            operation: "write fixture queue",
            path: context.component_dir.clone(),
            source,
        })?;
        let git = |args: &[&str]| {
            let output = std::process::Command::new("git")
                .args(args)
                .current_dir(project)
                .output()
                .unwrap();
            assert!(output.status.success(), "{output:?}");
        };
        git(&["add", "-A"]);
        git(&["commit", "--quiet", "-m", "seed fixture tasks"]);
        ledger.baseline = checkpoint::capture(context)?;
        ledger.definition_digest = definition_digest(&queue)?;
        ledger.expected_effects = effect_digest(context)?;
        let (head, branch) = checkpoint::head_branch(context)?;
        ledger.expected_head = Some(head);
        ledger.expected_branch = Some(branch);
        save(context, ledger, b"recovery fixture")?;
        Ok(queue.tasks.iter().map(|task| task.id.clone()).collect())
    }

    #[test]
    fn project_approval_rejects_changed_run_and_recovers_exact_original() {
        let (project, context, mut ledger) = recovery_fixture();
        let path = context.component_dir.join(LEDGER_PATH);
        let queue_path = context.component_dir.join("TODOS.yaml");
        let unchanged_queue = fs::read(&queue_path).unwrap();
        let original = fs::read(&path).unwrap();
        let task = |project: &Path, component: &Path, approval: Option<&str>| {
            retry_all::recover(project, component, approval)
        };
        let run = |token| recover_project_with(project.path(), token, fixture_run_component, task);
        let preview = run(None).unwrap();
        assert_eq!(fs::read(&path).unwrap(), original);
        let token = preview.approval.unwrap();
        assert_eq!(
            preview.apply_command,
            Some(format!("{COMMAND} --approve {token}"))
        );

        ledger.active_item = Some("changed".into());
        save(&context, &mut ledger, b"recovery fixture").unwrap();
        let changed = fs::read(&path).unwrap();
        assert!(run(Some(&token)).is_err());
        assert_eq!(fs::read(&path).unwrap(), changed);

        fs::write(&path, original).unwrap();
        let report = run(Some(&token)).unwrap();
        assert!(matches!(report.state, RecoveryState::Applied));
        assert!(!path.exists());
        assert_eq!(fs::read(&queue_path).unwrap(), unchanged_queue);
        assert!(matches!(
            run(None).unwrap().state,
            RecoveryState::NothingToRecover
        ));
    }

    #[test]
    fn project_batch_previews_and_applies_task_reset_and_run_recovery_under_one_approval() {
        let (project, context, mut ledger) = recovery_fixture();
        let run_path = context.component_dir.join(LEDGER_PATH);
        let queue_path = context.component_dir.join("TODOS.yaml");
        let ids = seed_unfinished_tasks(project.path(), &context, &mut ledger).unwrap();
        let unchanged_run = fs::read(&run_path).unwrap();

        let task = |project: &Path, component: &Path, approval: Option<&str>| {
            retry_all::recover(project, component, approval)
        };
        let batch = |token: Option<&str>| {
            recover_project_with(project.path(), token, fixture_run_component, task)
        };

        // Preview: nothing changed; the plan lists both recovery kinds.
        let preview = batch(None).unwrap();
        assert_eq!(fs::read(&run_path).unwrap(), unchanged_run);
        assert!(preview.message.contains("**Retained run:**"));
        assert!(preview.message.contains("**Tasks to ready:**"));
        for id in &ids {
            assert!(preview.message.contains(id), "preview must list `{id}`");
        }
        let token = preview
            .approval
            .expect("batch preview must produce an approval");
        assert_eq!(
            preview.apply_command,
            Some(format!("{COMMAND} --approve {token}"))
        );

        // A stale approval must not write anything.
        let stale = "sha256:".to_owned() + &"0".repeat(64);
        assert!(batch(Some(&stale)).is_err());
        assert_eq!(fs::read(&run_path).unwrap(), unchanged_run);

        // Apply under the exact approval: run recovered and tasks returned to ready.
        let applied = batch(Some(&token)).unwrap();
        assert!(matches!(applied.state, RecoveryState::Applied));
        assert!(!run_path.exists(), "retained run ledger must be recovered");
        let reloaded = parse(&fs::read_to_string(&queue_path).unwrap()).unwrap();
        assert!(
            reloaded
                .tasks
                .iter()
                .all(|task| task.status == TaskStatus::Pending),
            "every unfinished task must be ready again"
        );
        assert!(
            reloaded
                .tasks
                .iter()
                .all(|task| task.blocked_reason.is_none()),
            "blockers must be cleared when tasks return to ready"
        );

        // A second preview now reports nothing to recover (run gone, tasks ready).
        let again = batch(None).unwrap();
        assert!(matches!(again.state, RecoveryState::NothingToRecover));
        assert!(again.approval.is_none());
    }

    fn write_component_lock(context: &TaskContext, pid: u32) -> PathBuf {
        let path = TaskLock::task_lock_path(context).unwrap();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(
            &path,
            format!(
                "schema_version: 1\nstarted_at: \"2026-12-17T21:55:00Z\"\ntask_id: \"fixture\"\npid: {pid}\nnonce: 0123456789abcdef0123456789abcdef\n"
            ),
        )
        .unwrap();
        path
    }

    #[test]
    fn project_batch_releases_stale_component_locks_and_leaves_live_ones_alone() {
        let (project, context, mut ledger) = recovery_fixture();
        let ids = seed_unfinished_tasks(project.path(), &context, &mut ledger).unwrap();

        // A dead owner: the batch must release the lock and recover the
        // component in the same preview.
        let stale_pid = 4194300;
        let lock_path = write_component_lock(&context, stale_pid);
        assert!(lock_path.exists());
        let task = |project: &Path, component: &Path, approval: Option<&str>| {
            retry_all::recover(project, component, approval)
        };
        let preview =
            recover_project_with(project.path(), None, fixture_run_component, task).unwrap();
        assert!(
            !lock_path.exists(),
            "stale lock must be released by the preview"
        );
        assert!(
            preview.message.contains("Stale locks released"),
            "the preview must report the released lock: {}",
            preview.message
        );
        assert!(
            !preview.message.contains("Needs separate recovery"),
            "the released component must not be fenced: {}",
            preview.message
        );
        for id in &ids {
            assert!(preview.message.contains(id), "preview must list `{id}`");
        }

        // A live owner: the batch must leave the lock in place and report the
        // component under "Needs separate recovery".
        let live_pid = std::process::id();
        let lock_path = write_component_lock(&context, live_pid);
        assert!(lock_path.exists());
        let preview =
            recover_project_with(project.path(), None, fixture_run_component, task).unwrap();
        assert!(lock_path.exists(), "a live lock must never be released");
        assert!(
            preview.message.contains("Needs separate recovery"),
            "the locked component must be reported: {}",
            preview.message
        );
        fs::remove_file(&lock_path).unwrap();
    }

    #[test]
    fn project_batch_reports_components_it_cannot_recover_and_still_recovers_the_rest() {
        // A component whose retained run cannot be inspected (e.g. a held
        // operation lock) must be reported under "Needs separate recovery"
        // while the rest of the batch still previews and applies.
        let (project, context, mut ledger) = recovery_fixture();
        let queue_path = context.component_dir.join("TODOS.yaml");
        seed_unfinished_tasks(project.path(), &context, &mut ledger).unwrap();

        let failing_run =
            |_project: &Path, _component: &Path, _archive: bool, _approval: Option<&str>| {
                Err(KvistError::VcsCommitFailed {
                    reason: "component operation lock is held (fixture)".to_owned(),
                })
            };
        let task = |project: &Path, component: &Path, approval: Option<&str>| {
            retry_all::recover(project, component, approval)
        };
        let batch =
            |token: Option<&str>| recover_project_with(project.path(), token, failing_run, task);

        let preview = batch(None).unwrap();
        assert!(
            preview.message.contains("Needs separate recovery"),
            "the unrecoverable retained run must be reported separately"
        );
        assert!(preview.message.contains("**Tasks to ready:**"));
        assert!(preview.approval.is_some());
        // Applying must still perform the task reset for the planned part.
        let token = preview.approval.unwrap();
        let applied = batch(Some(&token)).unwrap();
        assert!(applied.message.contains("**Tasks to ready:**"));
        let reloaded = parse(&fs::read_to_string(&queue_path).unwrap()).unwrap();
        assert!(
            reloaded
                .tasks
                .iter()
                .all(|task| task.status == TaskStatus::Pending)
        );
    }
}
