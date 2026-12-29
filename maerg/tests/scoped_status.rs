use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

fn run(directory: &Path, arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(arguments)
        .current_dir(directory)
        .output()
        .unwrap()
}

fn project() -> tempfile::TempDir {
    let project = tempfile::tempdir().unwrap();
    maerg::init::initialize(project.path()).unwrap();
    let root = project.path().join("src");
    let source = fs::read_to_string(root.join("TODOS.yaml")).unwrap();
    let queue = maerg::task_queue::parse(&source).unwrap();
    let child_queue = source.replace(
        "parent_contract: null",
        &format!(
            "parent_contract:\n    path: ../CONTRACT.md\n    revision: {}",
            queue.component.contract_revision
        ),
    );
    for name in [
        "alpha",
        "alpha/child",
        "beta",
        "space child",
        "pipe|child",
        "-flag",
    ] {
        let directory = root.join(name);
        fs::create_dir_all(&directory).unwrap();
        for artifact in ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md", "IMPL.md"] {
            fs::copy(root.join(artifact), directory.join(artifact)).unwrap();
        }
        fs::write(directory.join("TODOS.yaml"), &child_queue).unwrap();
    }
    project
}

fn text(output: Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[test]
fn project_status_is_one_row_per_component_and_details_are_explicit() {
    let project = project();
    let overview = text(run(project.path(), &["status"]));
    let value: serde_json::Value = serde_json::from_str(&overview).unwrap();
    // One summary row per component, and no verbose detail by default.
    assert_eq!(value["summary"]["components"].as_array().unwrap().len(), 7);
    assert!(value.get("detail").is_none(), "{value}");
    let paths: Vec<&str> = value["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["path"].as_str().unwrap())
        .collect();
    for expected in [
        ".",
        "alpha",
        "alpha/child",
        "beta",
        "space child",
        "pipe|child",
        "-flag",
    ] {
        assert!(paths.contains(&expected), "{value}");
    }
    // Empty queues carry zero counts; no validation data leaks in.
    let root = value["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["path"] == ".")
        .unwrap();
    assert_eq!(root["total"], 0);
    assert_eq!(root["completed"], 0);
    assert!(value.get("root_artifacts").is_none(), "{value}");
    let detailed = text(run(project.path(), &["status", "--details"]));
    let detailed: serde_json::Value = serde_json::from_str(&detailed).unwrap();
    assert_eq!(
        detailed["detail"]["components"].as_array().unwrap().len(),
        7
    );
    assert!(
        detailed["detail"]["components"][0]["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|artifact| artifact["path"] == "REQUIREMENTS.md" && artifact["state"] == "valid"),
        "{detailed}"
    );
    let doctor = text(run(project.path(), &["doctor"]));
    let doctor: serde_json::Value = serde_json::from_str(&doctor).unwrap();
    assert_eq!(
        doctor["inspection"]["detail"]["components"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
}

#[test]
fn component_selection_is_exact_normalized_and_shared_by_every_format() {
    let project = project();
    for arguments in [vec!["init", "--quiet"], vec!["add", "."]] {
        assert!(
            Command::new("git")
                .args(arguments)
                .current_dir(project.path())
                .status()
                .unwrap()
                .success()
        );
    }
    for argument in [
        "alpha".to_owned(),
        "./alpha".to_owned(),
        "src/alpha".to_owned(),
        project.path().join("src/alpha").display().to_string(),
    ] {
        let output = text(run(project.path(), &["status", &argument]));
        let value: serde_json::Value = serde_json::from_str(&output).unwrap();
        let rows = value["summary"]["components"].as_array().unwrap();
        assert_eq!(rows.len(), 1, "{output}");
        assert_eq!(rows[0]["path"], "alpha");
        assert_eq!(rows[0]["state"], "current");
        assert_eq!(rows[0]["total"], 0);
        assert!(value.get("detail").is_none(), "{output}");
        let doctor = text(run(project.path(), &["doctor", "--component", &argument]));
        let doctor: serde_json::Value = serde_json::from_str(&doctor).unwrap();
        assert_eq!(
            doctor["inspection"]["detail"]["components"]
                .as_array()
                .unwrap()
                .len(),
            1,
            "{doctor}"
        );
        assert_eq!(
            doctor["inspection"]["detail"]["components"][0]["path"],
            "alpha"
        );
    }
    // Selection is the same for every `--format`: the CLI emits the
    // identical JSON value regardless.
    let value: serde_json::Value =
        serde_json::from_slice(&run(project.path(), &["status", "alpha"]).stdout).unwrap();
    assert_eq!(value["format_version"], 1);
    assert_eq!(value["summary"]["components"].as_array().unwrap().len(), 1);
    assert_eq!(value["summary"]["components"][0]["path"], "alpha");
    for format in ["json", "yaml", "markdown"] {
        let formatted = run(project.path(), &["--format", format, "status", "alpha"]);
        assert_eq!(
            formatted.stdout,
            run(project.path(), &["status", "alpha"]).stdout,
            "{format}"
        );
    }
    for component in [".", "space child", "pipe|child", "./-flag"] {
        let output = text(run(project.path(), &["status", component]));
        let value: serde_json::Value = serde_json::from_str(&output).unwrap();
        assert_eq!(
            value["summary"]["components"].as_array().unwrap().len(),
            1,
            "{output}"
        );
    }
}

#[test]
fn dot_component_roots_do_not_leak_peer_artifact_or_vcs_details() {
    let project = project();
    let configuration = project.path().join("kvist.toml");
    let configuration_text = fs::read_to_string(&configuration).unwrap();
    fs::write(
        &configuration,
        configuration_text.replace("component_root = \"src\"", "component_root = \".\""),
    )
    .unwrap();
    for artifact in [
        "REQUIREMENTS.md",
        "CONTRACT.md",
        "DESIGN.md",
        "TODOS.yaml",
        "IMPL.md",
    ] {
        fs::rename(
            project.path().join("src").join(artifact),
            project.path().join(artifact),
        )
        .unwrap();
    }
    let selected = text(run(project.path(), &["status", "src/alpha"]));
    let value: serde_json::Value = serde_json::from_str(&selected).unwrap();
    assert_eq!(value["summary"]["components"].as_array().unwrap().len(), 1);
    assert_eq!(value["summary"]["components"][0]["path"], "src/alpha");
    assert!(!selected.contains("src/beta/"), "{selected}");
    assert!(!selected.contains("src/alpha/child/"), "{selected}");
}

#[test]
fn scoped_validation_reports_native_diagnostics_without_inspecting_peer_results() {
    let project = project();
    fs::rename(
        project.path().join("src/beta"),
        project.path().join("src/src"),
    )
    .unwrap();
    let malformed = project.path().join("src/src/TODOS.yaml");
    fs::write(&malformed, "not a valid queue").unwrap();
    let selected = text(run(
        project.path(),
        &["--json", "validate", "--component", "alpha"],
    ));
    let report: serde_json::Value = serde_json::from_str(&selected).unwrap();
    assert_eq!(report["valid"], true);
    assert_eq!(report["components"].as_array().unwrap().len(), 1);
    assert_eq!(
        report["components"][0]["artifacts"][3]["path"],
        "src/alpha/TODOS.yaml"
    );

    let outside = tempfile::tempdir().unwrap();
    let target = project.path().to_str().unwrap();
    // Status reports the invalid state and that the queue is
    // unavailable; the diagnostic itself belongs to validate.
    let status = text(run(
        outside.path(),
        &["status", "--project", target, "src/src"],
    ));
    let value: serde_json::Value = serde_json::from_str(&status).unwrap();
    assert_eq!(value["summary"]["components"][0]["state"], "invalid");
    assert_eq!(
        value["summary"]["components"][0]["execution_blocker"]["label"],
        "task queue unavailable"
    );
    assert!(!status.contains("not a valid queue"), "{status}");
    let invalid = run(
        outside.path(),
        &["--json", "validate", "--component", "src/src", target],
    );
    assert_eq!(invalid.status.code(), Some(1));
    assert!(invalid.stdout.is_empty());
    let report: serde_json::Value = serde_json::from_slice(&invalid.stderr).unwrap();
    assert_eq!(report["valid"], false);
    assert_eq!(report["components"].as_array().unwrap().len(), 1);
    let queue = &report["components"][0]["artifacts"][3];
    assert_eq!(queue["path"], "src/src/TODOS.yaml");
    assert!(
        queue["reason"]
            .as_str()
            .unwrap()
            .contains("invalid TODO queue"),
        "{report}"
    );
    assert_eq!(fs::read_to_string(malformed).unwrap(), "not a valid queue");
}

#[test]
fn compact_task_progress_counts_states_and_only_suggests_ready_current_work() {
    use maerg::task_queue::{Task, TaskKind, TaskStatus, TaskTimestamps};
    let project = tempfile::tempdir().unwrap();
    maerg::init::initialize(project.path()).unwrap();
    // The Next-action column suggests execution, which requires an approved
    // execution policy: a sandbox configuration, a VCS worktree, and the
    // policy approval the task-command fixtures provide.
    let config_path = project.path().join("kvist.toml");
    let config = fs::read_to_string(&config_path).unwrap();
    let backend = fs::canonicalize("/usr/bin/true").unwrap();
    fs::write(
        config_path,
        format!(
            "{config}\n[task_run]\ncommit = \"manual\"\n\
             [test_policy]\nschema_version = 1\nworking_directory = \"component\"\n\
             environment_allowlist = []\ntimeout_seconds = 5\nmax_output_bytes = 1000\n\
             [[test_policy.commands]]\ncomponent = \".\"\ncommand = \"/usr/bin/true\"\n\
             [sandbox]\nschema_version = 1\nrunner = \"/usr/bin/true\"\nbackend = \"{}\"\nnetwork = \"deny\"\nenvironment_allowlist = []\nmount = \"component\"\n",
            backend.display()
        ),
    )
    .unwrap();
    for arguments in [
        vec!["init", "--quiet"],
        vec!["config", "user.name", "Fixture"],
        vec!["config", "user.email", "fixture@example.invalid"],
        vec!["config", "commit.gpgsign", "false"],
        vec!["add", "-A"],
        vec!["commit", "--quiet", "-m", "baseline"],
    ] {
        assert!(
            Command::new("git")
                .args(&arguments)
                .current_dir(project.path())
                .status()
                .unwrap()
                .success()
        );
    }
    let approval = run(project.path(), &["task", "approve-policy"]);
    assert!(approval.status.success(), "{approval:?}");
    let path = project.path().join("src/TODOS.yaml");
    let mut queue = maerg::task_queue::parse(&fs::read_to_string(&path).unwrap()).unwrap();
    let timestamp: maerg::task_queue::Timestamp =
        serde_json::from_str("\"2026-11-04T08:54:29Z\"").unwrap();
    let template = Task {
        item: None,
        id: "pending-work".into(),
        title: "Test compact progress".into(),
        description: "Expose deterministic progress and next actions.".into(),
        context: "Read-only status fixture.".into(),
        purpose: "Verify all workflow state counts.".into(),
        expected_outcome:
            "Counts are explicit; task-local blockers leave independent work eligible.".into(),
        regression_tests: Vec::new(),
        required_read_paths: Vec::new(),
        kind: TaskKind::Test,
        status: TaskStatus::Pending,
        depends_on: vec![],
        requirements: vec!["REQUIREMENTS.md#Task-selection-and-state-updates".into()],
        timestamps: TaskTimestamps {
            created_at: timestamp.clone(),
            updated_at: timestamp,
            completed_at: None,
            recovered: false,
        },
        blocked_reason: None,
        recovery_state: None,
        acceptance_id: None,
        disposition: None,
    };
    for (id, status) in [
        ("completed", TaskStatus::Completed),
        ("active", TaskStatus::InProgress),
        ("blocked", TaskStatus::Blocked),
        ("decision", TaskStatus::AwaitingDecision),
        ("pending-work", TaskStatus::Pending),
    ] {
        let mut task = template.clone();
        task.id = id.into();
        task.status = status;
        if status == TaskStatus::Completed {
            task.timestamps.completed_at = Some(task.timestamps.updated_at.clone());
        }
        if matches!(status, TaskStatus::Blocked | TaskStatus::AwaitingDecision) {
            task.blocked_reason = Some(
                "Explicit human arbitration required.\nFull evidence belongs outside status."
                    .into(),
            );
        }
        queue.tasks.push(task);
    }
    fs::write(&path, maerg::task_queue::serialize(&queue).unwrap()).unwrap();
    // Re-commit the queue so the checkpoint baseline is clean: the test asserts
    // the Next-action suggests execution, which a dirty baseline must not mask.
    for arguments in [vec!["add", "-A"], vec!["commit", "--quiet", "-m", "queue"]] {
        assert!(
            Command::new("git")
                .args(&arguments)
                .current_dir(project.path())
                .status()
                .unwrap()
                .success()
        );
    }
    // Level 1: one row with the counts; attention is level 2, so
    // the overview carries no reasons at all.
    for args in [&["status"][..], &["status", "."]] {
        let status = text(run(project.path(), args));
        let value: serde_json::Value = serde_json::from_str(&status).unwrap();
        let row = &value["summary"]["components"][0];
        assert_eq!(row["total"], 5);
        assert_eq!(row["completed"], 1);
        assert_eq!(row["ready_count"], 1);
        assert_eq!(row["in_progress"], 1);
        assert_eq!(row["stuck_count"], 1);
        assert_eq!(row["ask_count"], 1);
        assert_eq!(row["next"], "pending-work");
        assert!(!status.contains("Full evidence"), "{status}");
        // Bare `status` (level 1) carries no attention items; the
        // scoped `status .` (level 2) does.
        if args == ["status"] {
            assert!(value["summary"]["attention"].as_array().unwrap().is_empty());
        }
    }
    // Level 2: attention items with first-line reasons and the
    // exact next command; full evidence stays outside status.
    let scoped = text(run(project.path(), &["status", "."]));
    let value: serde_json::Value = serde_json::from_str(&scoped).unwrap();
    let attention = value["summary"]["attention"].as_array().unwrap();
    assert_eq!(attention.len(), 2);
    assert_eq!(attention[0]["task"], "blocked");
    assert_eq!(
        attention[0]["reason"],
        "Explicit human arbitration required."
    );
    assert_eq!(attention[0]["next"], "kvist status . blocked");
    assert_eq!(attention[1]["task"], "decision");
    assert_eq!(attention[1]["next"], "kvist decision . show decision");
    assert!(!scoped.contains("Full evidence"), "{scoped}");
    let detail = text(run(project.path(), &["decision", ".", "show", "decision"]));
    assert!(
        detail.contains("Full evidence belongs outside status."),
        "{detail}"
    );
    let validation = text(run(project.path(), &["validate"]));
    let validation: serde_json::Value = serde_json::from_str(&validation).unwrap();
    assert_eq!(validation["valid"], true, "{validation}");
    queue.tasks = vec![template];
    fs::write(&path, maerg::task_queue::serialize(&queue).unwrap()).unwrap();
    for arguments in [vec!["add", "-A"], vec!["commit", "--quiet", "-m", "ready"]] {
        assert!(
            Command::new("git")
                .args(&arguments)
                .current_dir(project.path())
                .status()
                .unwrap()
                .success()
        );
    }
    // A single ready task: the row names it as `next`.
    let ready = text(run(project.path(), &["status"]));
    let value: serde_json::Value = serde_json::from_str(&ready).unwrap();
    assert_eq!(value["summary"]["components"][0]["next"], "pending-work");
    assert!(
        Command::new("git")
            .args(["rm", "--cached", "VISION.md"])
            .current_dir(project.path())
            .output()
            .unwrap()
            .status
            .success()
    );
    // Untracked durable artifacts gate execution: the row shows an
    // execution blocker and suppresses `next`, so no presentation
    // can imply runnable work.
    let untracked = text(run(project.path(), &["status", "."]));
    let value: serde_json::Value = serde_json::from_str(&untracked).unwrap();
    assert_eq!(
        value["summary"]["components"][0]["execution_blocker"]["kind"],
        "policy-tracking"
    );
    assert!(
        value["summary"]["components"][0]["next"].is_null(),
        "{untracked}"
    );
    fs::write(project.path().join("VISION.md"), "# Invalid vision\n").unwrap();
    let unavailable = text(run(project.path(), &["status", "."]));
    let value: serde_json::Value = serde_json::from_str(&unavailable).unwrap();
    assert_eq!(value["project_state"], "invalid");
    assert!(value["summary"]["components"][0]["next"].is_null());
}

#[test]
fn explicit_project_and_positional_project_targets_remain_distinct_from_components() {
    let project = project();
    let outside = tempfile::tempdir().unwrap();
    let target = project.path().to_str().unwrap();
    let overview = text(run(outside.path(), &["status", target]));
    let overview: serde_json::Value = serde_json::from_str(&overview).unwrap();
    assert!(overview.get("detail").is_none(), "{overview}");
    assert_eq!(
        overview["summary"]["components"].as_array().unwrap().len(),
        7
    );
    let scoped = text(run(
        outside.path(),
        &["status", "--project", target, "alpha"],
    ));
    let scoped: serde_json::Value = serde_json::from_str(&scoped).unwrap();
    assert_eq!(scoped["summary"]["components"].as_array().unwrap().len(), 1);
    assert_eq!(scoped["summary"]["components"][0]["path"], "alpha");
    let root = text(run(project.path(), &["status", "."]));
    let root: serde_json::Value = serde_json::from_str(&root).unwrap();
    assert_eq!(root["summary"]["components"].as_array().unwrap().len(), 1);
    assert_eq!(root["summary"]["components"][0]["path"], ".");
    let explicit_project = text(run(
        project.path(),
        &["status", "--project", ".", "--details"],
    ));
    let explicit_project: serde_json::Value = serde_json::from_str(&explicit_project).unwrap();
    assert_eq!(
        explicit_project["detail"]["components"]
            .as_array()
            .unwrap()
            .len(),
        7
    );
    let nested = text(run(&project.path().join("src/alpha"), &["status"]));
    let nested: serde_json::Value = serde_json::from_str(&nested).unwrap();
    assert!(
        nested["summary"]["components"]
            .as_array()
            .unwrap()
            .iter()
            .any(|row| row["path"] == "beta"),
        "{nested}"
    );
}

#[test]
fn unknown_and_escaping_components_fail_instead_of_showing_the_project() {
    let project = project();
    for argument in ["unknown", "alpha/missing", "../alpha"] {
        let output = run(project.path(), &["status", argument]);
        assert!(!output.status.success(), "{argument}");
        let error = String::from_utf8(output.stderr).unwrap();
        assert!(
            error.contains("not discovered")
                || error.contains("not a discovered component")
                || error.contains("must be `.` or a normal path"),
            "{argument}: {error}"
        );
        assert!(!String::from_utf8_lossy(&output.stdout).contains("| Component |"));
    }
}

#[test]
fn compact_status_surfaces_queue_errors_global_diagnostics_and_empty_filters() {
    let project = project();
    fs::write(
        project.path().join("src/beta/TODOS.yaml"),
        "not a valid queue",
    )
    .unwrap();
    let before = fs::read(project.path().join("src/beta/TODOS.yaml")).unwrap();
    let overview = text(run(project.path(), &["status"]));
    let overview: serde_json::Value = serde_json::from_str(&overview).unwrap();
    // An unreadable queue reads `invalid` with zero counts and an
    // execution blocker; the queue diagnostic itself is validate's.
    let beta = overview["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["path"] == "beta")
        .expect("beta row");
    assert_eq!(beta["state"], "invalid");
    assert_eq!(beta["total"], 0);
    assert!(beta["execution_blocker"].is_object(), "{overview}");
    assert!(
        beta["execution_blocker"]["label"]
            .as_str()
            .unwrap_or("")
            .contains("task queue unavailable"),
        "{overview}"
    );
    assert_eq!(
        fs::read(project.path().join("src/beta/TODOS.yaml")).unwrap(),
        before
    );
    let unfinished = text(run(project.path(), &["status", "--unfinished"]));
    let value: serde_json::Value = serde_json::from_str(&unfinished).unwrap();
    let paths: Vec<&str> = value["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["path"].as_str().unwrap())
        .collect();
    assert!(!paths.contains(&"alpha"), "{unfinished}");
    assert!(paths.contains(&"beta"), "{unfinished}");
    fs::write(project.path().join("VISION.md"), "# Invalid vision\n").unwrap();
    // A broken root artifact invalidates the project; the scoped
    // verbose detail names the exact reason.
    let selected = text(run(project.path(), &["status", "--verbose", "alpha"]));
    let detail: serde_json::Value = serde_json::from_str(&selected).unwrap();
    assert_eq!(detail["project_state"], "invalid");
    assert!(
        detail["detail"]["root_artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|artifact| {
                artifact["path"] == "VISION.md"
                    && artifact["status"]
                        .as_str()
                        .unwrap()
                        .contains("line 1 must be")
            })
    );
}

#[test]
fn artifact_filters_imply_details_and_do_not_expand_component_scope() {
    let project = project();
    for (flag, included, excluded) in [
        ("--only-documents", "DESIGN.md", "IMPL.md"),
        ("--only-impls", "IMPL.md", "DESIGN.md"),
    ] {
        let selected = text(run(project.path(), &["status", "--verbose", "alpha", flag]));
        let detail: serde_json::Value = serde_json::from_str(&selected).unwrap();
        assert_eq!(detail["summary"]["components"].as_array().unwrap().len(), 1);
        let artifacts: Vec<&str> = detail["detail"]["components"][0]["artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .map(|artifact| artifact["path"].as_str().unwrap())
            .collect();
        assert!(artifacts.contains(&included), "{selected}");
        assert!(!artifacts.contains(&excluded), "{selected}");
        // The same filter at project scope covers every component.
        let all = text(run(project.path(), &["status", "--verbose", flag]));
        let all: serde_json::Value = serde_json::from_str(&all).unwrap();
        assert_eq!(all["detail"]["components"].as_array().unwrap().len(), 7);
    }
    let project = tempfile::tempdir().unwrap();
    maerg::init::initialize(project.path()).unwrap();
    let output = text(run(project.path(), &["status", "--unfinished"]));
    let value: serde_json::Value = serde_json::from_str(&output).unwrap();
    assert!(
        value["summary"]["components"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    // `--format` changes nothing: the same empty summary comes back.
    let formatted = run(
        project.path(),
        &["--format", "markdown", "status", "--unfinished"],
    );
    assert_eq!(
        formatted.stdout,
        run(project.path(), &["status", "--unfinished"]).stdout
    );
}
