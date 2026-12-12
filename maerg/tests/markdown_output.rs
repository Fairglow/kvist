use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[test]
fn ordinary_commands_emit_markdown_but_machine_routes_remain_native() {
    let dir = tempfile::tempdir().unwrap();
    let initialized = run(dir.path(), &["init"]);
    assert!(initialized.status.success());
    assert!(String::from_utf8_lossy(&initialized.stdout).starts_with("# "));
    assert!(
        Command::new("git")
            .args(["init", "--quiet"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["add", "."])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success()
    );
    for args in [
        vec!["status"],
        vec!["doctor"],
        vec!["validate"],
        vec!["tree"],
        vec!["help"],
        vec!["task", "next", "."],
    ] {
        let output = run(dir.path(), &args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.starts_with("# "), "{args:?}: {text}");
        assert!(!text.contains('\x1b'), "{args:?}: {text}");
    }
    let text = run(dir.path(), &["status", "--format", "text"]);
    assert!(String::from_utf8_lossy(&text.stdout).starts_with("status-format-version: 1"));
    let json = run(dir.path(), &["status", "--format", "json"]);
    assert!(serde_json::from_slice::<serde_json::Value>(&json.stdout).is_ok());
    let global_json = run(dir.path(), &["--json", "status"]);
    assert_eq!(json.stdout, global_json.stdout);
    let completions = run(dir.path(), &["completions", "bash"]);
    assert!(String::from_utf8_lossy(&completions.stdout).starts_with("_kvist()"));
}

#[test]
fn status_markdown_has_structured_document_and_task_facts() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["init"]).status.success());
    let status = run(dir.path(), &["status", "--details"]);
    let text = String::from_utf8(status.stdout).unwrap();
    // Valid artifacts are not itemized: the component states one ready line.
    assert!(text.contains("**Documents:** all valid"), "{text}");
    assert!(!text.contains("| Artifact | State |"), "{text}");
    assert!(text.contains("0/0 completed; no ready task"), "{text}");
    assert!(text.contains("Next"), "{text}");
    assert!(!text.contains("╭──"), "{text}");
}

#[test]
fn incomplete_human_repair_is_markdown_and_explicit_json_stays_native() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("kvist.toml"),
        "schema_version = 1\ncomponent_root = \"src\"\n",
    )
    .unwrap();
    let human = run(dir.path(), &["repair", "--dry-run"]);
    assert!(!human.status.success());
    assert!(String::from_utf8_lossy(&human.stderr).starts_with("# Artifact Recovery\n\n"));
    let machine = run(dir.path(), &["--json", "repair", "--dry-run"]);
    assert!(!machine.status.success());
    assert!(serde_json::from_slice::<serde_json::Value>(&machine.stderr).is_ok());
}

#[test]
fn validate_names_every_artifact_and_its_state() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["init"]).status.success());
    let output = run(dir.path(), &["validate"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with("# Artifact Validation"), "{text}");
    assert!(text.contains("**Result:** all artifacts valid"), "{text}");
    // The rigorous listing names each root artifact.
    assert!(text.contains("| kvist.toml | valid |"), "{text}");
    assert!(text.contains("| VISION.md | valid |"), "{text}");
    assert!(text.contains("| ARCHITECTURE.md | valid |"), "{text}");
    assert!(text.contains("| ROOT\\_CONTRACT.md | valid |"), "{text}");
    // And each component artifact under its component.
    assert!(text.contains("### Component: ."), "{text}");
    assert!(text.contains("| REQUIREMENTS.md | valid |"), "{text}");
    assert!(text.contains("| CONTRACT.md | valid |"), "{text}");
    assert!(text.contains("| DESIGN.md | valid |"), "{text}");
    assert!(text.contains("| TODOS.yaml | valid |"), "{text}");
    assert!(text.contains("| IMPL.md | valid |"), "{text}");

    let json = run(dir.path(), &["--json", "validate"]);
    assert!(json.status.success());
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["valid"], true, "{value}");
    assert!(
        value["root_artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .all(|entry| { entry["state"] == "valid" && entry["reason"].is_null() })
    );
    assert!(
        value["components"]
            .as_array()
            .unwrap()
            .iter()
            .all(|component| component["artifacts"]
                .as_array()
                .unwrap()
                .iter()
                .all(|entry| entry["state"] == "valid"))
    );
}

#[test]
fn validate_reports_each_invalid_artifact_with_its_reason() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["init"]).status.success());
    std::fs::write(dir.path().join("VISION.md"), "# Not a Kvist vision\n").unwrap();
    let output = run(dir.path(), &["validate"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("**Result:** issues found"), "{text}");
    assert!(text.contains("VISION.md | issue | invalid"), "{text}");
    // Other artifacts stay listed as valid.
    assert!(text.contains("| kvist.toml | valid |"), "{text}");

    let json = run(dir.path(), &["--json", "validate"]);
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["valid"], false, "{value}");
    let vision = value["root_artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "VISION.md")
        .expect("VISION.md entry");
    assert_eq!(vision["state"], "issue");
    assert!(
        vision["reason"].as_str().unwrap().contains("invalid"),
        "{vision}"
    );
}

#[test]
fn status_compacts_done_and_ready_work_but_names_attention() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["init"]).status.success());
    // A tracked project keeps durable-artifact checks quiet, so the report
    // focuses on tasks instead of tracking diagnostics.
    for args in [
        vec!["init", "--quiet"],
        vec!["add", "."],
        vec![
            "-c",
            "user.name=Fixture",
            "-c",
            "user.email=f@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "commit",
            "--quiet",
            "-m",
            "baseline",
        ],
    ] {
        assert!(
            Command::new("git")
                .args(&args)
                .current_dir(dir.path())
                .status()
                .unwrap()
                .success(),
            "{args:?}"
        );
    }
    let queue_path = dir.path().join("src/TODOS.yaml");
    // One completed standalone task plus one item whose completed phases
    // leave a single ready compliance-review phase.
    let queue = r#"schema_version: 1
component:
  requirements_revision: "sha256:0000000000000000000000000000000000000000000000000000000000000000"
  contract_revision: "sha256:1111111111111111111111111111111111111111111111111111111111111111"
  design_revision: "sha256:2222222222222222222222222222222222222222222222222222222222222222"
  parent_contract: null
  revalidation:
    state: current
    checked_at: "2026-08-28T13:03:02Z"
    stale_since: null
    causes: []
tasks:
  - id: done-implementation
    title: Done task
    description: A completed standalone task.
    context: Status fixture.
    purpose: Verify done tasks collapse.
    expected_outcome: The component states the completion count.
    kind: implementation
    status: completed
    depends_on: []
    requirements:
      - "REQUIREMENTS.md#Functional-requirements"
    timestamps:
      created_at: "2026-08-28T13:03:02Z"
      updated_at: "2026-08-28T13:03:02Z"
      completed_at: "2026-08-28T13:03:02Z"
    blocked_reason: null
    recovery_state: null
  - id: ready-task-implementation
    item: ready-task
    title: Ready implementation
    description: The implementation phase of the ready item.
    context: Status fixture.
    purpose: Keep the lifecycle valid.
    expected_outcome: The compliance phase depends on it.
    kind: implementation
    status: completed
    depends_on: []
    requirements:
      - "REQUIREMENTS.md#Functional-requirements"
    timestamps:
      created_at: "2026-08-28T13:03:02Z"
      updated_at: "2026-08-28T13:03:02Z"
      completed_at: "2026-08-28T13:03:02Z"
    blocked_reason: null
    recovery_state: null
  - id: ready-task-contract-tests
    item: ready-task
    title: Ready contract tests
    description: The contract-test phase of the ready item.
    context: Status fixture.
    purpose: Keep the lifecycle valid.
    expected_outcome: The compliance phase depends on it.
    kind: contract-test
    regression_tests:
      - "fixture_public_contract"
    status: completed
    depends_on:
      - "ready-task-implementation"
    requirements:
      - "REQUIREMENTS.md#Functional-requirements"
    timestamps:
      created_at: "2026-08-28T13:03:02Z"
      updated_at: "2026-08-28T13:03:02Z"
      completed_at: "2026-08-28T13:03:02Z"
    blocked_reason: null
    recovery_state: null
  - id: ready-task-source-review
    item: ready-task
    title: Ready source review
    description: The source-review phase of the ready item.
    context: Status fixture.
    purpose: Keep the lifecycle valid.
    expected_outcome: The compliance phase depends on it.
    kind: source-review
    status: completed
    depends_on:
      - "ready-task-contract-tests"
    requirements:
      - "REQUIREMENTS.md#Functional-requirements"
    timestamps:
      created_at: "2026-08-28T13:03:02Z"
      updated_at: "2026-08-28T13:03:02Z"
      completed_at: "2026-08-28T13:03:02Z"
    blocked_reason: null
    recovery_state: null
  - id: ready-task-security-audit
    item: ready-task
    title: Ready audit
    description: The security-audit phase of the ready item.
    context: Status fixture.
    purpose: Keep the lifecycle valid.
    expected_outcome: The compliance phase depends on it.
    kind: security-audit
    status: completed
    depends_on:
      - "ready-task-source-review"
    requirements:
      - "REQUIREMENTS.md#Functional-requirements"
    timestamps:
      created_at: "2026-08-28T13:03:02Z"
      updated_at: "2026-08-28T13:03:02Z"
      completed_at: "2026-08-28T13:03:02Z"
    blocked_reason: null
    recovery_state: null
  - id: ready-task-compliance-review
    item: ready-task
    title: Ready task
    description: A ready compliance-review phase.
    context: Status fixture.
    purpose: Verify the ready count.
    expected_outcome: One ready task is named.
    kind: compliance-review
    status: pending
    depends_on:
      - "ready-task-security-audit"
    requirements:
      - "REQUIREMENTS.md#Functional-requirements"
    timestamps:
      created_at: "2026-08-28T13:03:02Z"
      updated_at: "2026-08-28T13:03:02Z"
      completed_at: null
    blocked_reason: null
    recovery_state: null
"#;
    std::fs::write(&queue_path, queue).unwrap();
    let output = run(dir.path(), &["status", "."]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    // Ready work is a count plus the next task name, never an itemized list.
    // Phases of one delivery item collapse into one visible row, so the two
    // items appear as two rows: one done, one ready.
    assert!(
        text.contains("**Tasks:** 1 ready of 2 (1 completed)"),
        "{text}"
    );
    // The next ready task is named; the completed item is only counted.
    assert!(text.contains("ready-task"), "{text}");
    assert!(!text.contains("done-implementation"), "{text}");
    // Valid artifacts are stated as one ready line.
    assert!(text.contains("**Documents:** all valid"), "{text}");
}
