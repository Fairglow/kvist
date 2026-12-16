use std::process::Command;

fn run(dir: &std::path::Path, args: &[&str]) -> std::process::Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap()
}

#[test]
fn human_commands_render_through_blad_but_machine_routes_remain_native() {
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
fn bark_status_uses_the_compact_report_unless_json_was_requested() {
    let dir = tempfile::tempdir().unwrap();
    assert!(run(dir.path(), &["init"]).status.success());
    for args in [&["status"][..], &["status", "."]] {
        let output = Command::new(env!("CARGO_BIN_EXE_kvist"))
            .current_dir(dir.path())
            .env("KVIST_BARK_RESPONSE", "1")
            .args(args)
            .output()
            .unwrap();
        assert!(output.status.success(), "{output:?}");
        let response: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let mut rendered = Vec::new();
        blad::MarkdownRenderer::with_options(blad::RenderOptions::plain())
            .render_markdown(response["report"].as_str().unwrap(), &mut rendered)
            .unwrap();
        assert_eq!(run(dir.path(), args).stdout, rendered);
        assert!(response.get("root_artifacts").is_none(), "{response}");
    }
    let output = Command::new(env!("CARGO_BIN_EXE_kvist"))
        .current_dir(dir.path())
        .env("KVIST_BARK_RESPONSE", "1")
        .args(["--json", "status", "."])
        .output()
        .unwrap();
    assert_eq!(
        output.stdout,
        run(dir.path(), &["--json", "status", "."]).stdout
    );
}

#[test]
fn incomplete_human_repair_is_a_rendered_report_and_explicit_json_stays_native() {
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
    assert!(text.contains("Result: all artifacts valid"), "{text}");
    assert!(!text.contains("**Result:**"), "{text}");
    // The rigorous listing names each root artifact.
    for file in [
        "kvist.toml",
        "VISION.md",
        "ARCHITECTURE.md",
        "ROOT_CONTRACT.md",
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
    let output = run(dir.path(), &["validate"]);
    assert_eq!(output.status.code(), Some(1));
    let text = String::from_utf8(output.stderr).unwrap();
    assert!(text.contains("Result: issues found"), "{text}");
    assert!(
        text.lines().any(|line| {
            let mut cells = line.split('|').map(str::trim);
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
    text.lines()
        .any(|line| line.split('|').map(str::trim).eq(expected.iter().copied()))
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
    let output = run(dir.path(), &["status", "."]);
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    // The compact status table uses very short columns (ready / stuck / ask):
    // one dependency-ready task, nothing stuck, nothing awaiting a decision.
    assert!(
        has_row(&text, &[".", "current", "dep", "0", "0", ""]),
        "{text}"
    );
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
        let text = String::from_utf8(output.stdout).unwrap();
        // A finished component shows `done` with no counts: it is known to be
        // all-complete, so the tally is superfluous in the overview.
        assert!(
            has_row(&text, &[".", "current", "done", "-", "-", ""]),
            "{text}"
        );
        assert!(!text.lines().any(|line| line == "Attention"), "{text}");
        assert!(!text.contains("ready-task"), "{text}");
    }
}
