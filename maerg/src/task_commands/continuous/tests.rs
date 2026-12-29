use super::*;

#[test]
fn pass_digest_groups_outcomes_with_first_reason_line() {
    let mut digest = PassDigest::default();
    assert_eq!(digest.render("maerg"), "");
    digest.record("alpha", PassOutcome::Completed, None);
    digest.record(
        "beta",
        PassOutcome::Blocked,
        Some("test-command verification failed. Command: 'cargo clippy ...', Exit code: Some(101).\n---\nStdout:"),
    );
    digest.record(
        "gamma",
        PassOutcome::Deferred,
        Some("Awaiting usable architect guidance; no developer was invoked. missing input: ..."),
    );
    digest.record("beta", PassOutcome::Blocked, Some("second observation"));
    let rendered = digest.render("maerg");
    assert!(rendered.contains("Pass digest for component `maerg`:"));
    assert!(rendered.contains("Completed (1):\n- alpha"));
    assert!(rendered.contains("Blocked (2):"));
    assert!(rendered.contains("- beta: test-command verification failed."));
    assert!(
        !rendered.contains("Stdout:"),
        "only the first reason line is shown"
    );
    assert!(rendered.contains("Deferred (1):"));
    assert!(rendered.contains("Awaiting usable architect guidance"));
}

#[test]
fn projected_review_observes_private_source_and_contract_tests() {
    let projected = tempfile::tempdir().unwrap();
    let component = projected.path().join("demo");
    let suite = projected.path().join("tests/demo");
    fs::create_dir_all(component.join("src")).unwrap();
    fs::create_dir_all(component.join("lib/child")).unwrap();
    fs::create_dir_all(component.join(".kvist")).unwrap();
    fs::create_dir_all(suite.join("child")).unwrap();
    fs::write(component.join("src/lib.rs"), "private implementation").unwrap();
    fs::write(component.join("DESIGN.md"), "do not observe intent").unwrap();
    fs::write(component.join("lib/template.txt"), "source asset").unwrap();
    fs::write(component.join("lib/child/CONTRACT.md"), "child intent").unwrap();
    fs::write(component.join("lib/child/lib.rs"), "child implementation").unwrap();
    fs::write(component.join(".kvist/report.rs"), "prior review").unwrap();
    fs::write(suite.join("contract.rs"), "private contract case").unwrap();
    fs::write(suite.join("child/contract.rs"), "child contract case").unwrap();

    let source = TaskSource {
        project_dir: projected.path(),
        component_dir: &component,
    };
    let snapshot = source_snapshot(source).unwrap();
    assert_eq!(
        snapshot.files,
        BTreeMap::from([
            ("lib/template.txt".into(), "source asset".into()),
            ("src/lib.rs".into(), "private implementation".into()),
            (
                "tests/demo/contract.rs".into(),
                "private contract case".into()
            ),
        ])
    );
}

#[test]
fn keep_work_pages_hundreds_of_paths_but_approves_the_entire_snapshot() {
    let (_project, context, _) = recovery_fixture();
    let directory = context.component_dir.join(REVIEW_PATH);
    fs::create_dir_all(&directory).unwrap();
    for i in 0..250 {
        fs::write(directory.join(format!("report-{i:03}.md")), "review\n").unwrap();
    }
    let secret = || Ok(b"recovery fixture".to_vec());
    let preview =
        |page, size| recovery::recover_keep_work_page(&context, None, secret, page, size).unwrap();
    let first = preview(1, 50);
    let last = preview(5, 50);
    assert!(first.message.contains("250 changed checkpoint paths"));
    assert!(first.message.contains("report-000.md"));
    assert!(!first.message.contains("report-249.md"));
    assert!(last.message.contains("report-249.md"));
    assert_eq!(first.approval, last.approval);
    assert!(preview(1, 1000).message.contains("report-249.md"));
    assert!(recovery::recover_keep_work_page(&context, None, secret, 6, 50).is_err());
    let token = first.approval.unwrap();
    let lock = TaskLock::for_context(&context, "fixture", &Timestamp::now().unwrap()).unwrap();
    fs::write(directory.join("report-249.md"), "changed unseen file\n").unwrap();
    assert!(
        recovery::recover_keep_work_page(&context, Some((&token, &lock)), secret, 1, 50).is_err()
    );
    fs::write(directory.join("report-249.md"), "review\n").unwrap();
    let head = checkpoint::head_branch(&context).unwrap();
    let index =
        checkpoint::index_digest(&context, &checkpoint::capture(&context).unwrap()).unwrap();
    recovery::recover_keep_work_page(&context, Some((&token, &lock)), secret, 1, 50).unwrap();
    assert!(
        load(&context, &secret().unwrap())
            .unwrap()
            .unwrap()
            .manual_recovery
    );
    assert_eq!(checkpoint::head_branch(&context).unwrap(), head);
    assert_eq!(
        checkpoint::index_digest(&context, &checkpoint::capture(&context).unwrap()).unwrap(),
        index
    );
    lock.release().unwrap();
}

#[test]
fn mismatched_retained_baseline_is_not_replaced_by_a_dirty_snapshot() {
    let (_project, context, mut ledger) = recovery_fixture();
    let secret = b"recovery fixture";
    let directory = context.component_dir.join(REVIEW_PATH);
    fs::create_dir_all(&directory).unwrap();
    fs::write(directory.join("prior.md"), "historical review\n").unwrap();
    ledger.baseline = checkpoint::capture(&context).unwrap();
    let original_anchor = ledger.expected_head.clone();
    ledger.expected_effects = effect_digest(&context).unwrap();
    ledger.definition_digest =
        definition_digest(&read_queue(&context.component_dir).unwrap()).unwrap();
    save(&context, &mut ledger, secret).unwrap();
    let before = ledger.baseline.clone();
    let cancellation = checkpoint::capture(&context).unwrap();
    let lock = TaskLock::for_context(&context, "fixture", &Timestamp::now().unwrap()).unwrap();
    let result = reconcile_checkpoint(&context, &mut ledger, &cancellation);
    let error =
        persist_checkpoint_conflict(&context, &mut ledger, secret, &lock, result).unwrap_err();
    assert!(is_component_fence(&error));
    let retained = load(&context, secret).unwrap().unwrap();
    assert_eq!(retained.baseline, before);
    assert_eq!(retained.expected_head, original_anchor);
    assert!(retained.pending.is_none());
    assert!(
        retained
            .checkpoint_recovery
            .unwrap()
            .contains("dirty inventory")
    );
    lock.release().unwrap();
}

#[test]
fn retry_a_blocked_task_preserves_local_work_and_other_task_records() {
    let (project, context, _) = recovery_fixture();
    let queue_path = context.component_dir.join("TODOS.yaml");
    let mut queue = read_queue(&context.component_dir).unwrap();
    queue.tasks = parse(include_str!("../../../TODOS.yaml")).unwrap().tasks;
    let id = queue.tasks[0].public_id().to_owned();
    let other_tasks = queue.tasks[1..].to_vec();
    queue.tasks[0].status = TaskStatus::Blocked;
    queue.tasks[0].blocked_reason = Some("fixture failure".into());
    // A blocked task is not completed; clear any completion timestamp so the
    // synthetic fixture stays valid under the queue schema.
    queue.tasks[0].timestamps.completed_at = None;
    let before = serialize(&queue).unwrap();
    fs::write(&queue_path, &before).unwrap();
    let source = context.component_dir.join("src/lib.rs");
    fs::write(&source, "a local edit\n").unwrap();
    let original_ledger = fs::read(context.component_dir.join(LEDGER_PATH)).unwrap();

    let preview = recovery::recover_task_retry(project.path(), Path::new("."), &id, None).unwrap();
    let token = preview.approval.unwrap();
    assert_eq!(
        read_queue(&context.component_dir).unwrap().tasks[0].status,
        TaskStatus::Blocked
    );
    queue.tasks[0].blocked_reason = Some("different failure".into());
    fs::write(&queue_path, serialize(&queue).unwrap()).unwrap();
    assert!(
        recovery::recover_task_retry(project.path(), Path::new("."), &id, Some(&token)).is_err()
    );
    fs::write(&queue_path, before).unwrap();
    fs::write(&source, "new local edit\n").unwrap();
    recovery::recover_task_retry(project.path(), Path::new("."), &id, Some(&token)).unwrap();
    let after = read_queue(&context.component_dir).unwrap();
    assert_eq!(after.tasks[0].status, TaskStatus::Pending);
    assert!(after.tasks[0].blocked_reason.is_none());
    assert_eq!(after.tasks[1..], other_tasks);
    assert_eq!(fs::read_to_string(source).unwrap(), "new local edit\n");
    assert_eq!(
        fs::read(context.component_dir.join(LEDGER_PATH)).unwrap(),
        original_ledger
    );
}

#[test]
fn keep_work_replaces_stale_ledger_without_staging_review_or_source_files() {
    let (_project, context, mut legacy) = recovery_fixture();
    let secret = || Ok(b"recovery fixture".to_vec());
    let ledger_path = context.component_dir.join(LEDGER_PATH);
    let source = context.component_dir.join("src/lib.rs");
    let review = context.component_dir.join(REVIEW_PATH).join("retained.md");
    fs::create_dir(review.parent().unwrap()).unwrap();
    fs::write(&source, "local draft\n").unwrap();
    fs::write(&review, "retained evidence\n").unwrap();
    let before = checkpoint::capture(&context).unwrap();
    let index = checkpoint::index_digest(&context, &before).unwrap();
    let head = checkpoint::head_branch(&context).unwrap();
    legacy.phase = Phase::Paused;
    legacy.manual_recovery = true;
    legacy.expected_head = None;
    legacy.active_item = None;
    legacy.baseline = before.clone();
    legacy.expected_effects = effect_digest(&context).unwrap();
    save(&context, &mut legacy, &secret().unwrap()).unwrap();
    let original = fs::read(&ledger_path).unwrap();

    let preview = recovery::recover_keep_work(&context, None, secret).unwrap();
    assert!(preview.message.contains("retained.md"));
    assert!(
        preview
            .message
            .contains("keeps the approved commit frequency")
    );
    let token = preview.approval.unwrap();
    assert_eq!(fs::read(&ledger_path).unwrap(), original);

    let lock = TaskLock::for_context(&context, "fixture", &Timestamp::now().unwrap()).unwrap();
    fs::write(&source, "changed draft\n").unwrap();
    assert!(recovery::recover_keep_work(&context, Some((&token, &lock)), secret).is_err());
    fs::write(&source, "local draft\n").unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(&context.project_dir)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    git(&["add", "src/src/lib.rs"]);
    assert!(recovery::recover_keep_work(&context, Some((&token, &lock)), secret).is_err());
    git(&["restore", "--staged", "src/src/lib.rs"]);
    recovery::recover_keep_work(&context, Some((&token, &lock)), secret).unwrap();
    let mut replacement = load(&context, &secret().unwrap()).unwrap().unwrap();
    assert!(replacement.manual_recovery);
    assert_eq!(replacement.phase, Phase::Paused);
    assert!(replacement.active_item.is_none());
    assert!(replacement.pending.is_none());
    assert_ne!(replacement.baseline, before);
    assert_eq!(replacement.expected_head.as_deref(), Some(head.0.as_str()));
    assert_eq!(
        replacement.expected_branch.as_deref(),
        Some(head.1.as_str())
    );
    reconcile_checkpoint(&context, &mut replacement, &before).unwrap();
    assert_eq!(checkpoint::capture(&context).unwrap(), before);
    assert_eq!(checkpoint::index_digest(&context, &before).unwrap(), index);
    assert_eq!(checkpoint::head_branch(&context).unwrap(), head);
    let archive = context
        .component_dir
        .join(".kvist/run-recovery")
        .join(format!("{}.ledger", token.trim_start_matches("sha256:")));
    assert_eq!(fs::read(archive).unwrap(), original);
    lock.release().unwrap();
}

#[test]
fn keep_work_binds_legacy_inline_verification_evidence() {
    let (_project, context, _) = recovery_fixture();
    let secret = || Ok(b"recovery fixture".to_vec());
    let mut queue = read_queue(&context.component_dir).unwrap();
    queue.tasks = parse(include_str!("../../../TODOS.yaml")).unwrap().tasks;
    let journal = attempt_path(&context.component_dir, &queue.tasks[0].id).unwrap();
    fs::write(
        context.component_dir.join("TODOS.yaml"),
        serialize(&queue).unwrap(),
    )
    .unwrap();
    let output = "x".repeat(MAX_SCOPE_FILE_BYTES as usize);
    let record = |result| {
        format!(
            "{}\n",
            serde_json::json!({"phase": "verification", "result": result, "stdout": output})
        )
    };
    let retained = record("before");
    fs::write(&journal, &retained).unwrap();
    let token = recovery::recover_keep_work(&context, None, secret)
        .unwrap()
        .approval
        .unwrap();
    let lock = TaskLock::for_context(&context, "fixture", &Timestamp::now().unwrap()).unwrap();
    fs::write(&journal, record("edited")).unwrap();
    assert!(matches!(
        recovery::recover_keep_work(&context, Some((&token, &lock)), secret),
        Err(error) if error.to_string().contains("keep-work approval is stale")
    ));
    fs::write(&journal, &retained).unwrap();
    recovery::recover_keep_work(&context, Some((&token, &lock)), secret).unwrap();
    assert_eq!(fs::read_to_string(journal).unwrap(), retained);
    lock.release().unwrap();
}

#[test]
fn project_status_shows_unmatched_attempts_as_an_execution_fence() {
    let (project, context, _) = recovery_fixture();
    let dir = context.component_dir.join(".kvist-attempts");
    fs::create_dir(&dir).unwrap();
    fs::write(dir.join("removed.jsonl"), "retained evidence\n").unwrap();
    let inspection = crate::project_state::inspect(project.path()).unwrap();
    let markdown = crate::status_markdown::render_status_markdown(
        &inspection, false, false, false, false, false,
    );
    assert!(markdown.contains("removed.jsonl"), "{markdown}");
    assert!(markdown.contains("recover . attempts"), "{markdown}");
    assert!(!markdown.contains("kvist task run"), "{markdown}");
    let value = crate::status::render_status_value(&inspection, false, false, false, false, false);
    let json = serde_json::to_string(&value).unwrap();
    assert!(json.contains("removed.jsonl"), "{json}");
    assert!(json.contains("recover . attempts"), "{json}");
    assert!(!json.contains("kvist task run"), "{json}");
}

#[test]
fn retired_attempt_recovery_preserves_exact_bytes_and_does_not_change_the_queue() {
    let (project, context, _) = recovery_fixture();
    let dir = context.component_dir.join(".kvist-attempts");
    fs::create_dir(&dir).unwrap();
    let journal = dir.join("retired-task.jsonl");
    let original = b"{\"phase\":\"prepared\",\"attempt_id\":\"attempt-0002\"}\n";
    fs::write(&journal, original).unwrap();
    let queue_path = context.component_dir.join("TODOS.yaml");
    let queue = fs::read(&queue_path).unwrap();
    let preview = recovery::recover_retired_attempts(project.path(), Path::new("."), None).unwrap();
    assert!(preview.message.contains("retired-task"));
    assert!(preview.message.contains("unknown"));
    let token = preview.approval.unwrap();
    assert_eq!(fs::read(&journal).unwrap(), original);

    fs::write(&journal, b"{\"phase\":\"different\"}\n").unwrap();
    assert!(
        recovery::recover_retired_attempts(project.path(), Path::new("."), Some(&token)).is_err()
    );
    fs::write(&journal, original).unwrap();
    let report =
        recovery::recover_retired_attempts(project.path(), Path::new("."), Some(&token)).unwrap();
    assert!(report.message.contains("Archived"));
    assert!(!journal.exists());
    let archive = context.component_dir.join(".kvist/run-recovery");
    let retained = fs::read_dir(archive)
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(fs::read(retained).unwrap(), original);
    assert_eq!(fs::read(queue_path).unwrap(), queue);
    assert!(context.component_dir.join(LEDGER_PATH).is_file());
}

#[test]
fn stale_run_recovery_preserves_work_and_can_finish_an_interrupted_archive() {
    let (project, context, mut ledger) = recovery_fixture();
    let secret = || Ok(b"recovery fixture".to_vec());
    let file = context.component_dir.join(LEDGER_PATH);
    let queue = fs::read(context.component_dir.join("TODOS.yaml")).unwrap();
    let original = fs::read(&file).unwrap();
    let preview = recovery::recover(&context, false, None, secret).unwrap();
    assert!(preview.message.contains("Task definitions: changed"));
    let token = preview.approval.unwrap();
    assert_eq!(fs::read(&file).unwrap(), original);

    fs::write(context.component_dir.join("src/lib.rs"), "local edit").unwrap();
    let blocked = recovery::recover(&context, false, None, secret)
        .err()
        .unwrap();
    assert!(blocked.to_string().contains("modified, or untracked"));
    assert_eq!(fs::read(&file).unwrap(), original);
    fs::write(context.component_dir.join("src/lib.rs"), "baseline\n").unwrap();

    let lock = TaskLock::for_context(&context, "fixture", &Timestamp::now().unwrap()).unwrap();
    let held = recovery::recover_run(project.path(), Path::new("."), false, None)
        .err()
        .unwrap();
    assert!(
        held.to_string().contains("operation lock is held"),
        "{held}"
    );
    let error = recovery::keep_work(project.path(), Path::new("."), None, 1, 50)
        .err()
        .unwrap();
    assert!(
        error.to_string().contains("operation lock is held"),
        "{error}"
    );
    let directory = context.component_dir.join(".kvist/run-recovery");
    fs::create_dir(&directory).unwrap();
    let archived = directory.join(format!("{}.ledger", token.trim_start_matches("sha256:")));
    fs::write(&archived, &original).unwrap();
    recovery::recover(&context, false, Some((&token, &lock)), secret).unwrap();
    assert!(!file.exists());
    assert_eq!(fs::read(&archived).unwrap(), original);
    assert_eq!(
        fs::read(context.component_dir.join("TODOS.yaml")).unwrap(),
        queue
    );
    ledger.active_item = Some("new-run".into());
    save(&context, &mut ledger, &secret().unwrap()).unwrap();
    assert!(recovery::recover(&context, false, Some((&token, &lock)), secret).is_err());
    assert!(file.exists());
    lock.release().unwrap();
}

#[test]
fn exact_checkpoint_recovery_publishes_or_recognizes_only_the_prepared_commit() {
    for already_published in [false, true] {
        let (_project, context, mut ledger) = recovery_fixture();
        let secret = || Ok(b"recovery fixture".to_vec());
        let head = checkpoint::head_branch(&context).unwrap().0;
        fs::write(context.component_dir.join("src/lib.rs"), "prepared\n").unwrap();
        let after = checkpoint::capture(&context).unwrap();
        let prepared = checkpoint::prepare(
            &context,
            &head,
            &ledger.baseline,
            &after,
            "existing checkpoint",
        )
        .unwrap();
        ledger.pending = Some(prepared.clone());
        save(&context, &mut ledger, &secret().unwrap()).unwrap();
        let preserved = fs::read(context.component_dir.join(LEDGER_PATH)).unwrap();
        let refusal = recovery::recover_keep_work(&context, None, secret)
            .err()
            .unwrap();
        assert!(
            refusal.to_string().contains("no prepared checkpoint"),
            "{refusal}"
        );
        assert_eq!(
            fs::read(context.component_dir.join(LEDGER_PATH)).unwrap(),
            preserved
        );
        let preview = recovery::recover(&context, false, None, secret).unwrap();
        let token = preview.approval.unwrap();
        assert!(preview.message.contains(&prepared.commit_id));
        assert_eq!(checkpoint::head_branch(&context).unwrap().0, head);
        if already_published {
            checkpoint::finish(&context, &prepared).unwrap();
        }

        let lock = TaskLock::for_context(&context, "fixture", &Timestamp::now().unwrap()).unwrap();
        recovery::recover(&context, false, Some((&token, &lock)), secret).unwrap();
        lock.release().unwrap();
        assert_eq!(
            checkpoint::head_branch(&context).unwrap().0,
            prepared.commit_id
        );
        assert!(!context.component_dir.join(LEDGER_PATH).exists());
    }
}

pub(super) fn recovery_fixture() -> (tempfile::TempDir, TaskContext, Ledger) {
    let project = tempfile::tempdir().unwrap();
    let context = TaskContext {
        project_dir: project.path().to_path_buf(),
        component_dir: project.path().join("src"),
        component_path: PathBuf::from("."),
    };
    crate::init::initialize(project.path()).unwrap();
    fs::create_dir_all(context.component_dir.join("src")).unwrap();
    fs::write(context.component_dir.join("src/lib.rs"), "baseline\n").unwrap();
    let git = |args: &[&str]| {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(project.path())
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
    };
    for args in [
        ["init", "--quiet"].as_slice(),
        &["config", "user.name", "Fixture"],
        &["config", "user.email", "fixture@example.invalid"],
        &["config", "commit.gpgsign", "false"],
        &["add", "-A"],
        &["commit", "--quiet", "-m", "baseline"],
    ] {
        git(args);
    }
    crate::task_commands::accept(
        project.path(),
        &context.component_path,
        false,
        None,
        None,
        Some("isolated recovery fixture"),
        false,
    )
    .unwrap();
    git(&["commit", "--quiet", "-am", "accept fixture"]);
    let mut ledger = Ledger {
        version: LEDGER_VERSION,
        component: context.component_path.clone(),
        policy: TaskRunConfig::default(),
        policy_identity: String::from("fixture"),
        definition_digest: String::from("obsolete"),
        phase: Phase::Running,
        active_item: Some("old-run".into()),
        defer_checkpoints: false,
        manual_recovery: false,
        completed_items: BTreeSet::new(),
        baseline: checkpoint::capture(&context).unwrap(),
        expected_head: Some(checkpoint::head_branch(&context).unwrap().0),
        expected_branch: None,
        checkpoint_recovery: None,
        expected_effects: effect_digest(&context).unwrap(),
        pending: None,
        authentication_tag: String::new(),
    };
    save(&context, &mut ledger, b"recovery fixture").unwrap();
    (project, context, ledger)
}

#[test]
#[cfg(target_os = "linux")]
fn authenticated_inventory_ledger_can_exceed_source_file_bound() {
    let project = tempfile::tempdir().unwrap();
    let context = TaskContext {
        project_dir: project.path().to_path_buf(),
        component_dir: project.path().to_path_buf(),
        component_path: PathBuf::from("."),
    };
    let mut directory = project.path().join("src");
    for _ in 0..8 {
        directory.push("p".repeat(240));
    }
    fs::create_dir_all(&directory).unwrap();
    for index in 0..5000 {
        fs::write(
            directory.join(format!("{index:05}-{}", "f".repeat(220))),
            "x",
        )
        .unwrap();
    }
    fs::write(project.path().join("TODOS.yaml"), "fixture").unwrap();
    fs::write(project.path().join("IMPL.md"), "observations").unwrap();
    let mut ledger = Ledger {
        version: LEDGER_VERSION,
        component: PathBuf::from("."),
        policy: TaskRunConfig::default(),
        policy_identity: String::from("fixture"),
        definition_digest: String::from("fixture"),
        phase: Phase::Paused,
        active_item: None,
        defer_checkpoints: false,
        manual_recovery: false,
        completed_items: BTreeSet::new(),
        baseline: checkpoint::capture(&context).unwrap(),
        expected_head: None,
        expected_branch: None,
        checkpoint_recovery: None,
        expected_effects: String::from("fixture"),
        pending: None,
        authentication_tag: String::new(),
    };
    save(&context, &mut ledger, b"fixture-secret").unwrap();
    assert!(
        fs::metadata(project.path().join(LEDGER_PATH))
            .unwrap()
            .len()
            > MAX_SCOPE_FILE_BYTES
    );
    let restored = load(&context, b"fixture-secret").unwrap().unwrap();
    assert_eq!(restored.baseline, ledger.baseline);
    assert!(load(&context, b"wrong-secret").is_err());
}

#[test]
fn repository_queue_has_unambiguous_complete_lifecycle_items() {
    for text in [
        include_str!("../../../TODOS.yaml"),
        include_str!("../../../../blad/TODOS.yaml"),
        include_str!("../../../../sav/TODOS.yaml"),
        include_str!("../../../../skott/TODOS.yaml"),
    ] {
        let queue = parse(text).expect("repository queue");
        let groups = item_groups(&queue.tasks).expect("unambiguous lifecycle items");
        for task in crate::task_queue::current_phases(&queue.tasks)
            .into_iter()
            .filter(|task| task.status != TaskStatus::Completed)
        {
            let item = task.item.as_ref().expect("public delivery task identity");
            let phases = &groups[item];
            for kind in [
                TaskKind::ContractTest,
                TaskKind::SourceReview,
                TaskKind::SecurityAudit,
                TaskKind::ComplianceReview,
            ] {
                assert!(
                    phases
                        .iter()
                        .any(|id| task_by_id(&queue.tasks, id)
                            .is_some_and(|phase| phase.kind == kind)),
                    "{item} lacks {kind:?}"
                );
            }
        }
    }
}

#[test]
fn definition_binding_excludes_lifecycle_but_not_task_intent() {
    let mut queue = parse(include_str!("../../../TODOS.yaml")).expect("repository queue");
    let original = definition_digest(&queue).unwrap();
    queue.tasks[0].status = TaskStatus::Blocked;
    queue.tasks[0].blocked_reason = Some("operator stop".into());
    assert_eq!(definition_digest(&queue).unwrap(), original);
    queue.tasks[0]
        .required_read_paths
        .push("fixtures/spec.md".into());
    assert_ne!(definition_digest(&queue).unwrap(), original);
    queue.tasks[0].required_read_paths.clear();
    queue.tasks[0].expected_outcome.push_str(" changed");
    assert_ne!(definition_digest(&queue).unwrap(), original);
}

#[test]
fn lifecycle_stems_are_exact_not_arbitrary_prefixes() {
    assert_eq!(item_stem("feature-implement-code"), Some("feature".into()));
    assert_eq!(item_stem("implement-code"), Some(String::new()));
    assert_eq!(item_stem("feature-implementation"), None);
    assert_eq!(item_stem("featurewrite-tests"), None);
}

#[test]
fn commit_policy_is_typed_strict_and_defaults_to_items() {
    assert_eq!(
        toml::from_str::<TaskRunConfig>("").unwrap().commit,
        CommitFrequency::Item
    );
    for value in ["item", "task", "component", "manual"] {
        assert!(toml::from_str::<TaskRunConfig>(&format!("commit = {value:?}")).is_ok());
    }
    for invalid in ["commit = \"all\"", "commit = true", "commmit = \"manual\""] {
        assert!(toml::from_str::<TaskRunConfig>(invalid).is_err());
    }
}
