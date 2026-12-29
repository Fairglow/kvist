use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[test]
fn default_output_is_json_and_markdown_is_opt_in() {
    let dir = tempfile::tempdir().unwrap();
    let initialized = run(dir.path(), &["init"]);
    assert!(initialized.status.success());
    // `init` defaults to JSON; Markdown is an explicit opt-in.
    let value: serde_json::Value =
        serde_json::from_slice(&initialized.stdout).expect("default is JSON");
    assert_eq!(value["command"], "init");
    let markdown = run(dir.path(), &["--format", "markdown", "init", dir.path().to_str().unwrap()]);
    assert!(String::from_utf8_lossy(&markdown.stdout).starts_with("# Project Initialized"));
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
        vec!["--format", "markdown", "status"],
        vec!["--format", "markdown", "doctor"],
        vec!["--format", "markdown", "validate"],
        vec!["--format", "markdown", "tree"],
        vec!["--format", "markdown", "help"],
        vec!["--format", "markdown", "task", "next", "."],
    ] {
        let output = run(dir.path(), &args);
        assert!(output.status.success(), "{args:?}: {output:?}");
        let text = String::from_utf8(output.stdout).unwrap();
        assert!(text.starts_with("# "), "{args:?}: {text}");
        assert!(!text.contains('\x1b'), "{args:?}: {text}");
    }
    // The default for every one of these is JSON.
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
        let value: serde_json::Value =
            serde_json::from_slice(&output.stdout).expect("default is JSON");
        // Every command's JSON is a structured object; `validate`
        // reports `valid` instead of `status`.
        assert!(value.is_object(), "{args:?}");
        if args[0] == "validate" {
            assert_eq!(value["valid"], true, "{args:?}");
        } else {
            assert_eq!(value["status"], "success", "{args:?}");
        }
    }
    // `--format yaml` is a lossless conversion of the JSON value.
    let json: serde_json::Value =
        serde_json::from_slice(&run(dir.path(), &["status"]).stdout).unwrap();
    let yaml = run(dir.path(), &["--format", "yaml", "status"]);
    let parsed: serde_yaml::Value = serde_yaml::from_slice(&yaml.stdout).unwrap();
    assert_eq!(serde_json::to_value(parsed).unwrap(), json);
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
fn repair_failures_render_in_the_resolved_format() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("kvist.toml"),
        "schema_version = 1\ncomponent_root = \"src\"\n",
    )
    .unwrap();
    // Default (JSON): a JSON failure record on stderr.
    let machine = run(dir.path(), &["repair", "--dry-run"]);
    assert!(!machine.status.success());
    assert!(serde_json::from_slice::<serde_json::Value>(&machine.stderr).is_ok());
    // Markdown: a human report on stderr.
    let human = run(dir.path(), &["--format", "markdown", "repair", "--dry-run"]);
    assert!(!human.status.success());
    assert!(String::from_utf8_lossy(&human.stderr).starts_with("# Artifact Recovery\n\n"));
}

#[test]
fn validate_names_every_artifact_and_its_state() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["init"]).status.success());
    let output = run(dir.path(), &["--format", "markdown", "validate"]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.starts_with("# Artifact Validation"), "{text}");
    assert!(text.contains("Result: all artifacts valid"), "{text}");
    assert!(!text.contains("**Result:**"), "{text}");
    // The rigorous listing names each root artifact (`literal()`
    // escapes `_` in Markdown, so ROOT_CONTRACT.md renders escaped).
    for file in [
        "kvist.toml",
        "VISION.md",
        "ARCHITECTURE.md",
        "ROOT\\_CONTRACT.md",
    ] {
        assert!(has_row(&text, &[file, "valid", ""]), "{text}");
    }
    // And each component artifact under its component.
    assert!(text.contains("## Component: ."), "{text}");
    for file in [
        "REQUIREMENTS.md",
        "CONTRACT.md",
        "DESIGN.md",
        "TODOS.yaml",
        "IMPL.md",
    ] {
        assert!(
            has_row(&text, &[&format!("src/{file}"), "valid", ""]),
            "{text}"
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
    let output = run(dir.path(), &["--format", "markdown", "validate"]);
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("Result: issues found"), "{text}");
    assert!(
        text.lines().any(|line| {
            // Rows start with `|`, so the first split cell is empty.
            let mut cells = line.split('|').map(str::trim).skip(1);
            cells.next() == Some("VISION.md")
                && cells.next() == Some("issue")
                && cells
                    .next()
                    .is_some_and(|reason| reason.starts_with("invalid"))
        }),
        "{text}"
    );
    // Other artifacts stay listed as valid.
    assert!(has_row(&text, &["kvist.toml", "valid", ""]), "{text}");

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

fn has_row(text: &str, expected: &[&str]) -> bool {
    text.lines().any(|line| {
        // Rows start with `|`, so the first split cell is empty.
        // Trailing empty cells (an empty Next/Reason column) may or
        // may not appear in the split, so compare the first
        // `expected.len()` cells and allow a trailing empty split
        // cell beyond them.
        let cells: Vec<&str> = line.split('|').map(str::trim).skip(1).collect();
        cells.len() >= expected.len()
            && cells[..expected.len()]
                .iter()
                .zip(expected.iter())
                .all(|(cell, want)| cell == want)
    })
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
    // suppresses `next`, and Markdown marks the ready cell `dep`.
    assert!(row["execution_blocker"].is_object(), "{value}");
    assert!(row["next"].is_null(), "{value}");
    let markdown = run(dir.path(), &["--format", "markdown", "status", "."]);
    let text = String::from_utf8(markdown.stdout).unwrap();
    assert!(has_row(&text, &[".", "current", "1/2", "dep"]), "{text}");
    assert!(!text.contains("done-implementation"), "{text}");
    assert!(!text.contains("**Documents:**"), "{text}");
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
