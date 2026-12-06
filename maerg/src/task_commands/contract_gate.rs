use super::*;

pub(super) mod recovery;

pub(super) const HELD: &str = "contract-assertion-failed";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Hold {
    suite_digest: String,
    existing_tasks: BTreeSet<String>,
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
) -> Result<Option<String>> {
    ready_with_secret(context, source, task, queue, load_existing_recovery_secret)
}

fn ready_with_secret(
    context: &TaskContext,
    source: TaskSource<'_>,
    task: &Task,
    queue: &TaskQueue,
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
            return Err(journal_error(
                &path,
                &format!(
                    "resolve failed public-contract task `{}` before editing its retained suite",
                    other.public_id()
                ),
            ));
        }
    }
    let path = existing_attempt_path(&context.component_dir, &task.id);
    let journal = read_attempt_journal(&path)?;
    let Some((hold, event)) = latest_hold(&path, &journal, task)? else {
        return Ok(None);
    };
    let current = contract_suite_digest(source)?;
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
        return Err(journal_error(
            &path,
            "restore the exact retained public-contract tests before retrying",
        ));
    }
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
    if !corrections.any(|development| development.status == TaskStatus::Completed) {
        let reason = queued.map_or_else(
            || "schedule and complete a separate implementation task linked to the failed contract requirement before retrying".to_owned(),
            |id| format!("waiting for a linked implementation correction to complete; queued task `{id}` can satisfy this hold"),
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
    Ok(Some(current))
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
    ready_for_reverification(context, context.source(), task, queue)
        .err()
        .map(|error| error.to_string())
}

pub(super) fn has_hold(context: &TaskContext, task: &Task) -> Result<bool> {
    let path = existing_attempt_path(&context.component_dir, &task.id);
    Ok(read_attempt_journal(&path)?
        .events
        .iter()
        .any(|event| event["phase"] == HELD))
}

pub(super) fn record_verification(
    context: &TaskContext,
    task: &Task,
    queue: &TaskQueue,
    result: &VerificationResult,
    scopes: &Value,
) -> Result<String> {
    let path = attempt_path(&context.component_dir, &task.id)?;
    let attempt = next_attempt_id(&context.component_dir, task, &queue.tasks)?;
    if result.tests_failed {
        let suite = scopes["contract_tests"]
            .as_str()
            .filter(|value| valid_digest(value))
            .ok_or_else(|| {
                journal_error(&path, "missing verified public-contract suite identity")
            })?;
        retain_digest(&path, task, &attempt, queue, suite.to_owned())?;
    }
    append_json_attempt(
        &path,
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
    )?;
    Ok(attempt)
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
        assert!(ready_for_reverification(&context, source, &contract, &queue).is_err());
        let report = inspect_run(&context, &queue, true);
        assert!(report.checkpoint.is_none());
        assert!(report.contract_holds[&contract.id].contains("separate implementation task"));

        let mut development = task(
            "new-development",
            TaskKind::Implementation,
            TaskStatus::Pending,
        );
        queue.tasks.push(development.clone());
        assert!(ready_for_reverification(&context, source, &contract, &queue).is_err());
        let report = inspect_run(&context, &queue, true);
        assert!(report.contract_holds[&contract.id].contains("`new-development`"));
        development.status = TaskStatus::Completed;
        *queue.tasks.last_mut().unwrap() = development;
        assert!(
            ready_for_reverification(&context, source, &contract, &queue)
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
            ready_for_reverification(&context, source, &contract, &queue)
                .unwrap()
                .is_some()
        );

        fs::write(&entry, b"weakened assertions").unwrap();
        assert!(
            ready_for_reverification(&context, source, &contract, &queue)
                .unwrap_err()
                .to_string()
                .contains("restore the exact retained")
        );
        fs::write(&entry, b"retained assertions").unwrap();
        retain(source, &path, &contract, "attempt-0002", &queue).unwrap();
        assert!(ready_for_reverification(&context, source, &contract, &queue).is_err());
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
        assert!(ready_for_reverification(&context, context.source(), &corrective, &queue).is_err());

        let project = tempfile::tempdir().unwrap();
        let component = project.path().join("src");
        let detached = TaskSource {
            project_dir: project.path(),
            component_dir: &component,
        };
        assert!(
            ready_for_reverification(&context, detached, &corrective, &queue)
                .unwrap()
                .is_none()
        );
        assert!(ready_for_reverification(&context, detached, &held, &queue).is_err());
    }
}
