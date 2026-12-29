use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[test]
fn cli_always_emits_one_compact_json_line() {
    let dir = tempfile::tempdir().unwrap();
    let initialized = run(dir.path(), &["init"]);
    assert!(initialized.status.success());
    // Every result is one compact JSON line, NDJSON-shaped.
    let value: serde_json::Value = serde_json::from_slice(&initialized.stdout).expect("JSON");
    assert_eq!(value["command"], "init");
    assert_eq!(
        initialized
            .stdout
            .iter()
            .filter(|byte| **byte == b'\n')
            .count(),
        1
    );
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
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
        // Every command's JSON is a structured object; `validate`
        // reports `valid` instead of `status`.
        assert!(value.is_object(), "{args:?}");
        if args[0] == "validate" {
            assert_eq!(value["valid"], true, "{args:?}");
        } else {
            assert_eq!(value["status"], "success", "{args:?}");
        }
        assert_eq!(
            output.stdout.iter().filter(|byte| **byte == b'\n').count(),
            1,
            "{args:?} must be one JSON line"
        );
    }
    // `--format` is accepted (Bark honours it at its own boundary)
    // but the CLI still emits the identical JSON line for every
    // format: rendering is the caller's job.
    for format in ["json", "yaml", "markdown", "md"] {
        let formatted = run(dir.path(), &["--format", format, "status"]);
        let plain = run(dir.path(), &["status"]);
        assert!(formatted.status.success(), "{format}: {formatted:?}");
        assert_eq!(
            formatted.stdout, plain.stdout,
            "{format} must not change the CLI output"
        );
        serde_json::from_slice::<serde_json::Value>(&formatted.stdout)
            .expect("formatted CLI output is still JSON");
    }
    // `overview` and `text` are not formats.
    for bad in ["overview", "text"] {
        let output = run(dir.path(), &["--format", bad, "status"]);
        assert!(!output.status.success(), "{bad} must be rejected");
    }
    let completions = run(dir.path(), &["completions", "bash"]);
    assert!(String::from_utf8_lossy(&completions.stdout).starts_with("_kvist()"));
}

#[test]
fn bark_shell_receives_the_canonical_json_value() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["init"]).status.success());
    // The shell always receives the canonical structured value as
    // JSON; Bark renders it as YAML with Markdown prose fields.
    let output = Command::new(env!("CARGO_BIN_EXE_kvist"))
        .current_dir(dir.path())
        .env("KVIST_BARK_RESPONSE", "1")
        .args(["status"])
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(response["command"], "status");
    assert_eq!(
        response["summary"]["components"].as_array().unwrap().len(),
        1
    );
    assert!(response.get("root_artifacts").is_none(), "{response}");
    let direct = run(dir.path(), &["status"]);
    assert_eq!(output.stdout, direct.stdout);
}

#[test]
fn repair_failures_are_json_records_on_stderr() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("kvist.toml"),
        "schema_version = 1\ncomponent_root = \"src\"\n",
    )
    .unwrap();
    // Failures are one JSON record on stderr, whatever `--format`
    // says: the CLI never renders, so there is no Markdown variant.
    for args in [
        vec!["repair", "--dry-run"],
        vec!["--format", "markdown", "repair", "--dry-run"],
        vec!["--format", "yaml", "repair", "--dry-run"],
    ] {
        let output = run(dir.path(), &args);
        assert!(!output.status.success(), "{args:?}");
        let record: serde_json::Value =
            serde_json::from_slice(&output.stderr).expect("JSON failure record");
        assert_eq!(record["command"], "repair", "{args:?}");
        assert_eq!(record["status"], "error", "{args:?}");
    }
}

#[test]
fn validate_names_every_artifact_and_its_state() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["init"]).status.success());
    let output = run(dir.path(), &["validate"]);
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["valid"], true, "{value}");
    // The value names each root artifact and each component artifact.
    for file in [
        "kvist.toml",
        "VISION.md",
        "ARCHITECTURE.md",
        "ROOT_CONTRACT.md",
    ] {
        assert!(
            value["root_artifacts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["path"] == file && entry["state"] == "valid"),
            "{value}"
        );
    }
    for file in [
        "REQUIREMENTS.md",
        "CONTRACT.md",
        "DESIGN.md",
        "TODOS.yaml",
        "IMPL.md",
    ] {
        assert!(
            value["components"][0]["artifacts"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["path"] == format!("src/{file}") && entry["state"] == "valid"),
            "{value}"
        );
    }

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
    assert_eq!(output.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&output.stderr).unwrap();
    assert_eq!(value["valid"], false, "{value}");
    assert_eq!(value["status"], "error", "{value}");
    let vision = value["root_artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["path"] == "VISION.md")
        .expect("VISION.md entry");
    assert_eq!(vision["state"], "issue");
    assert!(
        vision["reason"].as_str().unwrap().starts_with("invalid"),
        "{vision}"
    );
    // Other artifacts stay listed as valid.
    assert!(
        value["root_artifacts"]
            .as_array()
            .unwrap()
            .iter()
            .any(|entry| entry["path"] == "kvist.toml" && entry["state"] == "valid"),
        "{value}"
    );

    let json = run(dir.path(), &["--json", "validate"]);
    assert_eq!(json.status.code(), Some(1));
    let value: serde_json::Value = serde_json::from_slice(&json.stderr).unwrap();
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
fn status_collapses_delivery_item_phases_and_completed_work() {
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
    let header = std::fs::read_to_string(&queue_path).unwrap();
    let (header, _) = header.split_once("\ntasks:").unwrap();
    let tasks = r#"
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
    std::fs::write(&queue_path, format!("{header}{tasks}")).unwrap();
    // Delivery-item phases collapse to one visible task per item:
    // the queue has 6 records but only 2 visible tasks.
    let output = run(dir.path(), &["status", "."]);
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let row = &value["summary"]["components"][0];
    assert_eq!(row["total"], 2, "{value}");
    assert_eq!(row["completed"], 1);
    assert_eq!(row["ready_count"], 1);
    assert_eq!(row["stuck_count"], 0);
    assert_eq!(row["ask_count"], 0);
    // No approved execution policy in this fixture: the blocker
    // suppresses `next`.
    assert!(row["execution_blocker"].is_object(), "{value}");
    assert!(row["next"].is_null(), "{value}");
    // Collapsed phases never appear as rows: only the two visible
    // tasks are carried in the value.
    assert_eq!(row["total"], 2, "{value}");
    assert!(
        !serde_json::to_string(&value)
            .unwrap()
            .contains("done-implementation"),
        "{value}"
    );
    let tasks = tasks
        .replace("status: pending", "status: completed")
        .replace(
            "completed_at: null",
            "completed_at: \"2026-08-28T13:03:02Z\"",
        );
    std::fs::write(&queue_path, format!("{header}{tasks}")).unwrap();
    for args in [&["status"][..], &["status", "."]] {
        let output = run(dir.path(), args);
        assert!(output.status.success(), "{output:?}");
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let row = &value["summary"]["components"][0];
        assert_eq!(row["completed"], row["total"], "{value}");
        assert_eq!(row["ready_count"], 0);
        assert!(row["next"].is_null());
        assert!(value["summary"]["attention"].as_array().unwrap().is_empty());
    }
}
