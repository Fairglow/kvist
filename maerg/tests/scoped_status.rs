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

fn component_rows(text: &str) -> Vec<&str> {
    text.lines()
        .skip_while(|line| !line.starts_with("Component") || !line.contains("| Next"))
        .skip(1)
        .take_while(|line| !line.trim().is_empty())
        .collect()
}

fn has_component(text: &str, path: &str) -> bool {
    component_rows(text).iter().any(|line| {
        // The compact table has six columns (Component | State | ready | stuck |
        // ask | Next); the component path is the first cell. Split on the column
        // separator ` | ` (space-pipe-space) rather than every `|`, so a component
        // path that itself contains a `|` does not add a spurious split point: the
        // embedded pipe is escaped by `literal()` as `\|` and carries no surrounding
        // spaces, so it is not a separator. The first field is unescaped back to the
        // plain path for comparison.
        line.split(" | ")
            .next()
            .map(|cell| cell.trim().trim_start_matches('|').replace("\\|", "|"))
            .is_some_and(|cell| cell == path)
    })
}

#[test]
fn project_status_is_one_row_per_component_and_details_are_explicit() {
    let project = project();
    let overview = text(run(project.path(), &["status"]));
    assert_eq!(component_rows(&overview).len(), 7, "{overview}");
    assert!(has_component(&overview, "."), "{overview}");
    assert!(overview.contains("No tasks"), "{overview}");
    assert!(has_component(&overview, "alpha"), "{overview}");
    assert!(!overview.contains("all valid"), "{overview}");
    assert!(has_component(&overview, "pipe|child"), "{overview}");
    assert!(!overview.contains("## Component:"), "{overview}");
    assert!(!overview.contains("| VCS artifact |"), "{overview}");
    assert!(!overview.contains("### Changed document:"), "{overview}");
    let detailed = text(run(project.path(), &["status", "--details"]));
    assert_eq!(detailed.matches("## Component:").count(), 7, "{detailed}");
    assert!(
        detailed.contains("Tasks: 0/0 completed; no ready task"),
        "{detailed}"
    );
    assert!(text(run(project.path(), &["doctor"])).contains("## Component: alpha"));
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
        assert!(
            has_component(&output, "alpha") && output.contains("No tasks"),
            "{output}"
        );
        assert!(!output.contains("## Component:"), "{output}");
        assert!(!has_component(&output, "beta"), "{output}");
        assert!(!has_component(&output, "alpha/child"), "{output}");
        let doctor = text(run(project.path(), &["doctor", "--component", &argument]));
        assert_eq!(doctor.matches("## Component:").count(), 1, "{doctor}");
        assert!(doctor.contains("## Component: alpha\n"), "{doctor}");
    }
    let native = run(project.path(), &["status", "alpha", "--format", "json"]);
    assert!(native.status.success());
    let value: serde_json::Value = serde_json::from_slice(&native.stdout).unwrap();
    assert_eq!(value["format_version"], 1);
    assert_eq!(value["components"].as_array().unwrap().len(), 1);
    assert_eq!(value["components"][0]["path"], "alpha");
    assert_eq!(
        native.stdout,
        run(project.path(), &["--json", "status", "alpha"]).stdout
    );
    let native_text = text(run(
        project.path(),
        &["status", "alpha", "--format", "text"],
    ));
    assert!(native_text.starts_with("status-format-version: 1\n"));
    assert_eq!(native_text.matches("\ncomponent: ").count(), 1);
    assert!(native_text.contains("\ncomponent: alpha state: current\n"));
    for component in [".", "space child", "pipe|child", "./-flag"] {
        let output = text(run(project.path(), &["status", component]));
        assert_eq!(component_rows(&output).len(), 1, "{output}");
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
    let selected = text(run(
        project.path(),
        &["status", "src/alpha", "--format", "json"],
    ));
    let value: serde_json::Value = serde_json::from_str(&selected).unwrap();
    assert_eq!(value["components"].as_array().unwrap().len(), 1);
    assert_eq!(value["components"][0]["path"], "src/alpha");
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
    let status = text(run(
        outside.path(),
        &["status", "--project", target, "src/src"],
    ));
    assert!(
        status.contains(&format!("kvist validate --component src/src {target}")),
        "{status}"
    );
    assert!(!status.contains("YAML"), "{status}");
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
    for args in [&["status"][..], &["status", "."]] {
        let status = text(run(project.path(), args));
        // The compact status table uses very short columns (ready / stuck /
        // ask): one ready task, one stuck (blocked), one awaiting a decision.
        // In-progress is not an overview column — it is not actionable here, so
        // it stays out of the compact table to save space.
        // The compact ready/stuck/ask cells read 1 / 1 / 1 for this queue (one
        // ready, one stuck, one awaiting). Check cell-wise so the table's column
        // padding does not break a naive substring match.
        assert!(
            component_rows(&status).iter().any(|row| {
                let cells: Vec<&str> = row.split('|').map(str::trim).collect();
                cells.get(2) == Some(&"1")
                    && cells.get(3) == Some(&"1")
                    && cells.get(4) == Some(&"1")
            }),
            "compact ready/stuck/ask cells 1/1/1: {status}"
        );
        assert!(
            status.contains("pending-work - kvist task run ."),
            "{status}"
        );
        for task in ["blocked", "decision"] {
            let line = status
                .lines()
                .find(|line| line.contains(&format!("kvist decision . show {task}")))
                .unwrap();
            assert!(
                line.contains("Explicit human arbitration required."),
                "{line}"
            );
        }
        assert!(!status.contains("Full evidence"), "{status}");
        assert!(!status.contains("```"), "{status}");
    }
    let detail = text(run(project.path(), &["decision", ".", "show", "decision"]));
    assert!(
        detail.contains("Full evidence belongs outside status."),
        "{detail}"
    );
    let validation = text(run(project.path(), &["validate"]));
    assert!(validation.contains("all artifacts valid"), "{validation}");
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
    let ready = text(run(project.path(), &["status"]));
    assert!(ready.contains("kvist task run . pending-work"), "{ready}");
    assert!(
        Command::new("git")
            .args(["rm", "--cached", "VISION.md"])
            .current_dir(project.path())
            .output()
            .unwrap()
            .status
            .success()
    );
    let untracked = text(run(project.path(), &["status", "."]));
    assert!(untracked.contains("VISION.md: untracked"), "{untracked}");
    // The compact table marks a dependency-ready task as `dep` in the ready
    // column when execution is gated. Check the ready cell (index 2) cell-wise
    // so the table's column padding does not break a naive substring match.
    assert!(
        component_rows(&untracked)
            .iter()
            .any(|row| row.split('|').map(str::trim).nth(2) == Some("dep")),
        "{untracked}"
    );
    assert!(!untracked.contains("kvist task run"), "{untracked}");
    fs::write(project.path().join("VISION.md"), "# Invalid vision\n").unwrap();
    let unavailable = text(run(project.path(), &["status", "."]));
    assert!(!unavailable.contains("kvist task run"), "{unavailable}");
    assert!(unavailable.contains("VISION.md: invalid"), "{unavailable}");
}

#[test]
fn explicit_project_and_positional_project_targets_remain_distinct_from_components() {
    let project = project();
    let outside = tempfile::tempdir().unwrap();
    let target = project.path().to_str().unwrap();
    let overview = text(run(outside.path(), &["status", target]));
    assert!(!overview.contains("## Component:"), "{overview}");
    let scoped = text(run(
        outside.path(),
        &["status", "--project", target, "alpha"],
    ));
    assert!(
        has_component(&scoped, "alpha") && scoped.contains("No tasks"),
        "{scoped}"
    );
    assert!(!has_component(&scoped, "beta"), "{scoped}");
    let root = text(run(project.path(), &["status", "."]));
    assert!(
        has_component(&root, ".") && root.contains("No tasks"),
        "{root}"
    );
    assert!(!has_component(&root, "alpha"), "{root}");
    let explicit_project = text(run(
        project.path(),
        &["status", "--project", ".", "--details"],
    ));
    assert_eq!(
        explicit_project.matches("## Component:").count(),
        7,
        "{explicit_project}"
    );
    let nested = text(run(&project.path().join("src/alpha"), &["status"]));
    assert!(has_component(&nested, "beta"), "{nested}");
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
    // An unreadable queue leaves the task counts unavailable, so the compact
    // ready/stuck/ask cells are empty (`-`); the component state still reads
    // `invalid` and the attention section surfaces the queue error.
    assert!(
        component_rows(&overview).iter().any(|row| {
            let cells: Vec<&str> = row.split('|').map(str::trim).collect();
            cells.first() == Some(&"beta")
                && cells.get(1) == Some(&"invalid")
                && cells.get(2) == Some(&"-")
                && cells.get(3) == Some(&"-")
                && cells.get(4) == Some(&"-")
        }),
        "{overview}"
    );
    assert!(
        overview.contains("beta: TODOS.yaml is invalid; details: kvist validate --component beta"),
        "{overview}"
    );
    assert_eq!(
        fs::read(project.path().join("src/beta/TODOS.yaml")).unwrap(),
        before
    );
    let unfinished = text(run(project.path(), &["status", "--unfinished"]));
    assert!(!has_component(&unfinished, "alpha"), "{unfinished}");
    assert!(has_component(&unfinished, "beta"), "{unfinished}");
    fs::write(project.path().join("VISION.md"), "# Invalid vision\n").unwrap();
    let selected = text(run(project.path(), &["status", "alpha"]));
    assert!(selected.contains("(invalid)"), "{selected}");
    assert!(selected.contains("VISION.md"), "{selected}");
    assert!(selected.contains("line 1 must be"), "{selected}");
    assert!(selected.contains("kvist repair"), "{selected}");
}

#[test]
fn artifact_filters_imply_details_and_do_not_expand_component_scope() {
    let project = project();
    for (flag, included, excluded) in [
        ("--only-documents", "DESIGN.md (valid)", "IMPL.md"),
        ("--only-impls", "IMPL.md (valid)", "DESIGN.md"),
    ] {
        let selected = text(run(project.path(), &["status", "alpha", flag]));
        let component = selected.split("## Component:").nth(1).unwrap();
        assert!(component.contains(included), "{selected}");
        assert!(!component.contains(excluded), "{selected}");
        assert_eq!(selected.matches("## Component:").count(), 1);
        assert_eq!(
            text(run(project.path(), &["status", flag]))
                .matches("## Component:")
                .count(),
            7
        );
    }
    let project = tempfile::tempdir().unwrap();
    maerg::init::initialize(project.path()).unwrap();
    let output = text(run(project.path(), &["status", "--unfinished"]));
    assert!(output.contains("No components match"), "{output}");
}
