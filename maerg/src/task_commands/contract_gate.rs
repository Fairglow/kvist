use super::*;

pub(super) mod recovery;

pub(super) const HELD: &str = "contract-assertion-failed";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hold {
    suite_digest: String,
    existing_tasks: BTreeSet<String>,
}

pub(super) struct DetachedCorrection {
    failed_attempt: String,
    held_suite: String,
    corrected_suite: String,
}

impl DetachedCorrection {
    pub(super) fn record(&self, path: &Path, task: &Task, attempt: &str) -> Result<()> {
        append_json_attempt(
            path,
            &serde_json::json!({
                "schema_version": ATTEMPT_SCHEMA_VERSION,
                "task_id": task.id,
                "attempt_id": attempt,
                "phase": "contract-fixture-retry",
                "failed_attempt": self.failed_attempt,
                "retained_suite": self.held_suite,
                "corrected_suite": self.corrected_suite,
                "consent": "selected-task-run",
            }),
            "record the exact committed contract fixture correction",
        )
    }
}

pub(super) fn detached_correction(
    context: &TaskContext,
    task: &Task,
    secret: impl FnOnce() -> Result<Vec<u8>>,
    committed_suite: impl FnOnce() -> Result<String>,
) -> Result<Option<DetachedCorrection>> {
    if task.kind != TaskKind::ContractTest || task.regression_tests.is_empty() {
        return Ok(None);
    }
    let path = existing_attempt_path(&context.component_dir, &task.id);
    let journal = read_attempt_journal(&path)?;
    let Some((hold, event)) = latest_hold(&path, &journal, task)? else {
        return Ok(None);
    };
    let failed_attempt = event["attempt_id"]
        .as_str()
        .ok_or_else(|| journal_error(&path, "contract hold is missing its attempt ID"))?
        .to_owned();
    let assessed = assess_attempt_journal(&path, journal, &task.id, &secret()?)?;
    let scope = assessed
        .attempts
        .get(&failed_attempt)
        .and_then(|attempt| attempt.prepared.as_ref())
        .filter(|prepared| prepared.private_projection && !prepared.authentication_tag.is_empty())
        .and_then(|prepared| match prepared.approved_write_scope.as_slice() {
            [scope] => Some(scope),
            _ => None,
        });
    let Some(scope) = scope else {
        return Ok(None);
    };
    let corrected_suite = committed_suite()?;
    Ok(
        (corrected_suite != hold.suite_digest && corrected_suite != scope.pre_digest).then_some(
            DetachedCorrection {
                failed_attempt,
                held_suite: hold.suite_digest,
                corrected_suite,
            },
        ),
    )
}

pub(super) fn retain(
    source: TaskSource<'_>,
    journal: &Path,
    task: &Task,
    attempt_id: &str,
    queue: &TaskQueue,
) -> Result<()> {
    retain_digest(
        journal,
        task,
        attempt_id,
        queue,
        contract_suite_digest(source)?,
    )
}

fn retain_digest(
    journal: &Path,
    task: &Task,
    attempt_id: &str,
    queue: &TaskQueue,
    suite_digest: String,
) -> Result<()> {
    let hold = Hold {
        suite_digest,
        existing_tasks: queue.tasks.iter().map(|task| task.id.clone()).collect(),
    };
    append_json_attempt(
        journal,
        &serde_json::json!({
            "schema_version": 1,
            "phase": HELD,
            "task_id": task.id,
            "attempt_id": attempt_id,
            "hold": hold,
        }),
        "retain failed public-contract assertions",
    )
}

fn latest_hold<'a>(
    path: &Path,
    journal: &'a AttemptJournal,
    task: &Task,
) -> Result<Option<(Hold, &'a Value)>> {
    let Some(event) = journal
        .events
        .iter()
        .rev()
        .find(|event| event["phase"] == HELD)
    else {
        return Ok(None);
    };
    let hold: Hold = serde_json::from_value(event["hold"].clone()).map_err(|source| {
        journal_error(
            path,
            &format!("malformed contract verification hold: {source}"),
        )
    })?;
    if event["schema_version"] != ATTEMPT_SCHEMA_VERSION
        || event["task_id"] != task.id
        || !event["attempt_id"].as_str().is_some_and(valid_attempt_id)
        || !valid_digest(&hold.suite_digest)
    {
        return Err(journal_error(
            path,
            "invalid retained public-contract failure identity",
        ));
    }
    Ok(Some((hold, event)))
}

pub(super) fn ready_for_reverification(
    context: &TaskContext,
    source: TaskSource<'_>,
    task: &Task,
    queue: &TaskQueue,
    correction: Option<&DetachedCorrection>,
) -> Result<Option<String>> {
    ready_with_secret(
        context,
        source,
        task,
        queue,
        correction,
        load_existing_recovery_secret,
    )
}

fn ready_with_secret(
    context: &TaskContext,
    source: TaskSource<'_>,
    task: &Task,
    queue: &TaskQueue,
    correction: Option<&DetachedCorrection>,
    secret: impl FnOnce() -> Result<Vec<u8>>,
) -> Result<Option<String>> {
    if task.kind != TaskKind::ContractTest {
        return Ok(None);
    }
    let private_phases = (source.project_dir != context.project_dir)
        .then(|| {
            continuous::item_groups(&queue.tasks)?
                .into_values()
                .find(|phases| phases.contains(&task.id))
                .ok_or_else(|| {
                    journal_error(
                        &context.component_dir,
                        "private contract task has no delivery item",
                    )
                })
        })
        .transpose()?;
    for other in queue.tasks.iter().filter(|other| {
        other.id != task.id
            && other.kind == TaskKind::ContractTest
            && other.status != TaskStatus::Completed
            && private_phases
                .as_ref()
                .is_none_or(|phases| phases.contains(&other.id))
    }) {
        let path = existing_attempt_path(&context.component_dir, &other.id);
        if read_attempt_journal(&path)?
            .events
            .iter()
            .any(|event| event["phase"] == HELD)
        {
            let reason = format!(
                "resolve failed public-contract task `{}` before editing its retained suite",
                other.public_id()
            );
            return Err(if private_phases.is_some() {
                KvistError::TaskDeferred {
                    task_id: task.public_id().to_owned(),
                    reason,
                }
            } else {
                journal_error(&path, &reason)
            });
        }
    }
    let path = existing_attempt_path(&context.component_dir, &task.id);
    let journal = read_attempt_journal(&path)?;
    let Some((hold, event)) = latest_hold(&path, &journal, task)? else {
        if correction.is_some() {
            return Err(journal_error(
                &path,
                "the admitted contract fixture hold disappeared",
            ));
        }
        return Ok(None);
    };
    let current = contract_suite_digest(source)?;
    if let Some(correction) = correction {
        if private_phases.is_some()
            && current == correction.corrected_suite
            && hold.suite_digest == correction.held_suite
            && event["attempt_id"] == correction.failed_attempt
        {
            return Ok(Some(current));
        }
        return Err(KvistError::TaskDeferred {
            task_id: task.public_id().to_owned(),
            reason: "The projected tests no longer match the committed fixture correction; no verification ran.".into(),
        });
    }
    if current != hold.suite_digest {
        if private_phases.is_none() {
            let binding = recovery::Binding::new(context, queue, task, event, &hold, &current)?;
            if binding.approved(context, secret)? {
                return Ok(Some(current));
            }
            let command = recovery::command(context, task, "explain the fixture correction");
            return Err(journal_error(
                &path,
                &format!(
                    "restore the exact retained public-contract tests, or review the failed evidence and corrected fixture and preview `{command}` before retrying"
                ),
            ));
        }
        return Err(KvistError::TaskDeferred {
            task_id: task.public_id().to_owned(),
            reason: format!(
                "The projected tests differ from the retained failed suite. {}",
                detached_guidance(context, task)
            ),
        });
    }
    if let Some(reason) = linked_development_hold(task, queue, &hold) {
        return Err(if private_phases.is_some() {
            KvistError::TaskDeferred {
                task_id: task.public_id().to_owned(),
                reason: format!("{reason}. {}", detached_guidance(context, task)),
            }
        } else {
            journal_error(&path, &reason)
        });
    }
    Ok(Some(current))
}

fn linked_development_hold(task: &Task, queue: &TaskQueue, hold: &Hold) -> Option<String> {
    let mut corrections = queue
        .tasks
        .iter()
        .filter(|development| {
            development.kind == TaskKind::Implementation
                && !hold.existing_tasks.contains(&development.id)
                && development
                    .requirements
                    .iter()
                    .any(|clause| task.requirements.contains(clause))
        })
        .peekable();
    let queued = corrections.peek().map(|task| task.public_id());
    (!corrections.any(|development| development.status == TaskStatus::Completed)).then(|| {
        queued.map_or_else(
            || "schedule and complete a separate implementation task linked to the failed contract requirement before retrying".to_owned(),
            |id| format!("waiting for a linked implementation correction to complete; queued task `{id}` can satisfy this hold"),
        )
    })
}

pub(super) fn detached_guidance(context: &TaskContext, task: &Task) -> String {
    format!(
        "For a fixture defect, have the independent test writer correct it, commit the corrected suite, and run `kvist task run {} {}`.",
        decisions::component_argument(&context.component_path),
        decisions::shell_token(task.public_id())
    )
}

pub(super) fn require_suite(scopes: &Value, suite: Option<&str>) -> Result<()> {
    if let Some(suite) = suite
        && scopes["contract_tests"] != suite
    {
        return Err(KvistError::AgentEvidenceFailed {
            reason: "public-contract suite changed after reverification admission; inspect the hold before retrying".into(),
        });
    }
    Ok(())
}

pub(super) fn shared_hold(context: &TaskContext, task: &Task, queue: &TaskQueue) -> Option<String> {
    ready_for_reverification(context, context.source(), task, queue, None)
        .err()
        .map(|error| error.to_string())
}

pub(super) fn detached_hold(
    context: &TaskContext,
    task: &Task,
    queue: &TaskQueue,
) -> Option<String> {
    let inspect = || -> Result<Option<String>> {
        if task.kind != TaskKind::ContractTest {
            return Ok(None);
        }
        let path = existing_attempt_path(&context.component_dir, &task.id);
        let journal = read_attempt_journal(&path)?;
        let Some((hold, _)) = latest_hold(&path, &journal, task)? else {
            return Ok(None);
        };
        let reason = linked_development_hold(task, queue, &hold);
        if reason.is_some()
            && detached_correction(context, task, load_existing_recovery_secret, || {
                checkpoint::shelves::publishing_contract_suite(context)
            })?
            .is_some()
        {
            return Ok(None);
        }
        Ok(reason.map(|reason| {
            format!(
                "Retained public-contract assertions failed; {reason}. {}",
                detached_guidance(context, task)
            )
        }))
    };
    match inspect() {
        Ok(reason) => reason,
        Err(error) => Some(error.to_string()),
    }
}

pub(super) fn has_hold(context: &TaskContext, task: &Task) -> Result<bool> {
    let path = existing_attempt_path(&context.component_dir, &task.id);
    Ok(read_attempt_journal(&path)?
        .events
        .iter()
        .any(|event| event["phase"] == HELD))
}

pub(super) fn record_verification(
    path: &Path,
    task: &Task,
    attempt: &str,
    queue: &TaskQueue,
    result: &VerificationResult,
    scopes: &Value,
) -> Result<()> {
    if result.tests_failed {
        let suite = scopes["contract_tests"]
            .as_str()
            .filter(|value| valid_digest(value))
            .ok_or_else(|| {
                journal_error(path, "missing verified public-contract suite identity")
            })?;
        retain_digest(path, task, attempt, queue, suite.to_owned())?;
    }
    append_json_attempt(
        path,
        &serde_json::json!({
            "schema_version": ATTEMPT_SCHEMA_VERSION,
            "phase": "verification-finished",
            "task_id": task.id,
            "attempt_id": attempt,
            "result": if result.success { "success" } else { "failure" },
            "command": result.command,
            "exit_code": result.exit_code,
            "regression_tests": task.regression_tests,
            "expected_test_result": "green",
            "source_scopes": scopes,
        }),
        "record public-contract verification without agent execution",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(super) fn task(id: &str, kind: TaskKind, status: TaskStatus) -> Task {
        let now = Timestamp::now().unwrap();
        Task {
            item: None,
            id: id.into(),
            title: id.into(),
            description: "Exercise fixture assertions.".into(),
            context: "Test recovery without model access.".into(),
            purpose: "Preserve the public contract.".into(),
            expected_outcome: "The named assertion still runs.".into(),
            regression_tests: vec!["exposes_promised_behavior".into()],
            required_read_paths: Vec::new(),
            kind,
            status,
            depends_on: Vec::new(),
            requirements: vec!["REQUIREMENTS.md#REQ-PUBLIC".into()],
            timestamps: crate::task_queue::TaskTimestamps {
                created_at: now.clone(),
                updated_at: now.clone(),
                completed_at: (status == TaskStatus::Completed).then_some(now),
                recovered: false,
            },
            blocked_reason: None,
            recovery_state: None,
            acceptance_id: None,
            disposition: None,
        }
    }

    #[test]
    fn selected_detached_retry_pins_a_correction_not_the_pre_authoring_suite() {
        let project = tempfile::tempdir().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("src"),
            component_path: PathBuf::from("src"),
        };
        let projected = tempfile::tempdir().unwrap();
        let component = projected.path().join("src");
        let source = TaskSource {
            project_dir: projected.path(),
            component_dir: &component,
        };
        let suite = projected.path().join("tests/src");
        fs::create_dir_all(&suite).unwrap();
        let file = suite.join("contract.rs");
        fs::write(&file, "pre-authoring fixture").unwrap();
        let original = contract_suite_digest(source).unwrap();
        let mut queue = read_queue(&context.component_dir).unwrap();
        let mut phase = task(
            "public-contract",
            TaskKind::ContractTest,
            TaskStatus::Pending,
        );
        phase.item = Some("delivery".into());
        queue.tasks.push(phase.clone());
        let path = attempt_path(&context.component_dir, &phase.id).unwrap();
        let attempt = "attempt-0001";
        let secret = b"detached fixture test";
        let mut prepared = PreparedAttempt {
            schema_version: ATTEMPT_SCHEMA_VERSION,
            attempt_id: attempt.into(),
            task_id: phase.id.clone(),
            phase: "prepared".into(),
            pre_status: "pending".into(),
            pre_queue_digest: digest(b"queue"),
            intended_post_queue_digest: digest(b"queue"),
            policy_identity: digest(b"policy"),
            runner_identity: digest(b"runner"),
            approved_write_scope: vec![contract_write_scope(projected.path(), &suite).unwrap()],
            timestamp: Timestamp::now().unwrap(),
            operation_lock_digest: digest(b"lock"),
            private_projection: true,
            authentication_tag: String::new(),
        };
        prepared.authentication_tag = prepared_attempt_tag(secret, &prepared).unwrap();
        append_json_attempt(&path, &prepared, "test prepared evidence").unwrap();
        fs::write(&file, "failed private assertion").unwrap();
        retain(source, &path, &phase, attempt, &queue).unwrap();
        let evidence = fs::read(&path).unwrap();
        let admit =
            |suite| detached_correction(&context, &phase, || Ok(secret.to_vec()), || Ok(suite));
        assert!(admit(original).unwrap().is_none());
        assert!(
            admit(contract_suite_digest(source).unwrap())
                .unwrap()
                .is_none()
        );

        fs::write(&file, "corrected assertion").unwrap();
        let corrected = contract_suite_digest(source).unwrap();
        let approval = admit(corrected.clone()).unwrap().unwrap();
        assert!(ready_for_reverification(&context, source, &phase, &queue, None).is_err());
        assert_eq!(
            ready_for_reverification(&context, source, &phase, &queue, Some(&approval)).unwrap(),
            Some(corrected)
        );
        fs::write(&file, "late edit").unwrap();
        assert!(
            ready_for_reverification(&context, source, &phase, &queue, Some(&approval)).is_err()
        );
        assert_eq!(fs::read(&path).unwrap(), evidence);
    }

    #[test]
    fn failed_contract_needs_new_linked_development_and_the_same_assertions() {
        let project = tempfile::tempdir().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("src"),
            component_path: PathBuf::from("."),
        };
        let config = project.path().join("kvist.toml");
        fs::write(
            &config,
            format!(
                "{}\n[task_run]\ncommit = \"manual\"\n",
                fs::read_to_string(&config).unwrap()
            ),
        )
        .unwrap();
        let mut queue = read_queue(&context.component_dir).unwrap();
        let contract = task(
            "public-contract",
            TaskKind::ContractTest,
            TaskStatus::Pending,
        );
        queue.tasks.push(contract.clone());
        queue.tasks.push(task(
            "existing-development",
            TaskKind::Implementation,
            TaskStatus::Completed,
        ));
        let tests = project.path().join("tests/src");
        fs::create_dir_all(&tests).unwrap();
        let entry = tests.join("contract.rs");
        fs::write(&entry, b"retained assertions").unwrap();
        let path = attempt_path(&context.component_dir, &contract.id).unwrap();
        let source = context.source();
        retain(source, &path, &contract, "attempt-0001", &queue).unwrap();
        let journal = read_attempt_journal(&path).unwrap();
        assess_attempt_journal(&path, journal, &contract.id, b"unused").unwrap();
        assert!(ready_for_reverification(&context, source, &contract, &queue, None).is_err());
        let report = inspect_run(&context, &queue, true);
        assert!(report.checkpoint.is_none());
        assert!(report.contract_holds[&contract.id].contains("separate implementation task"));

        let mut development = task(
            "new-development",
            TaskKind::Implementation,
            TaskStatus::Pending,
        );
        queue.tasks.push(development.clone());
        assert!(ready_for_reverification(&context, source, &contract, &queue, None).is_err());
        let report = inspect_run(&context, &queue, true);
        assert!(report.contract_holds[&contract.id].contains("`new-development`"));
        development.status = TaskStatus::Completed;
        *queue.tasks.last_mut().unwrap() = development;
        assert!(
            ready_for_reverification(&context, source, &contract, &queue, None)
                .unwrap()
                .is_some()
        );
        assert!(
            inspect_run(&context, &queue, true)
                .contract_holds
                .is_empty()
        );

        fs::create_dir(tests.join("child")).unwrap();
        fs::write(tests.join("child/contract.rs"), b"child assertions").unwrap();
        assert!(
            ready_for_reverification(&context, source, &contract, &queue, None)
                .unwrap()
                .is_some()
        );

        fs::write(&entry, b"weakened assertions").unwrap();
        assert!(
            ready_for_reverification(&context, source, &contract, &queue, None)
                .unwrap_err()
                .to_string()
                .contains("restore the exact retained")
        );
        fs::write(&entry, b"retained assertions").unwrap();
        retain(source, &path, &contract, "attempt-0002", &queue).unwrap();
        assert!(ready_for_reverification(&context, source, &contract, &queue, None).is_err());
    }

    #[test]
    fn held_assertions_block_a_shared_suite_but_not_an_independent_projection() {
        let project = tempfile::tempdir().unwrap();
        crate::init::initialize(project.path()).unwrap();
        let context = TaskContext {
            project_dir: project.path().to_owned(),
            component_dir: project.path().join("src"),
            component_path: PathBuf::from("."),
        };
        let mut queue = read_queue(&context.component_dir).unwrap();
        let mut held = task("held-contract", TaskKind::ContractTest, TaskStatus::Blocked);
        held.item = Some("held".into());
        let mut corrective = task(
            "corrective-contract",
            TaskKind::ContractTest,
            TaskStatus::Pending,
        );
        corrective.item = Some("corrective".into());
        queue.tasks.extend([held.clone(), corrective.clone()]);
        let path = attempt_path(&context.component_dir, &held.id).unwrap();
        retain(context.source(), &path, &held, "attempt-0001", &queue).unwrap();
        assert!(
            ready_for_reverification(&context, context.source(), &corrective, &queue, None)
                .is_err()
        );

        let project = tempfile::tempdir().unwrap();
        let component = project.path().join("src");
        let detached = TaskSource {
            project_dir: project.path(),
            component_dir: &component,
        };
        assert!(
            ready_for_reverification(&context, detached, &corrective, &queue, None)
                .unwrap()
                .is_none()
        );
        assert!(ready_for_reverification(&context, detached, &held, &queue, None).is_err());
    }
}
