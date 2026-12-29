use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use maerg::init::initialize;
use tempfile::TempDir;

const GENERATED_REQUIREMENTS_REVISION: &str =
    "sha256:bd53663c2dc76fdcbe58b111c0174a7550a3e3fe773a1c3e4a14196c1089dfa0";
const GENERATED_CONTRACT_REVISION: &str =
    "sha256:5b1ca85f5cf281a47758174810ce1feb11d2a399a7aab2c965f99ba00abb27de";
const GENERATED_DESIGN_REVISION: &str =
    "sha256:6d6579ce1b018dce3b34e87afd72b494d27692ada8d54003b0a10ecd74abed17";

fn run_kvist(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(arguments)
        .output()
        .expect("run kvist command")
}

fn valid_queue(requirements_revision: &str, parent_revision: Option<&str>, tasks: &str) -> String {
    let parent = match parent_revision {
        Some(revision) => {
            format!("  parent_contract:\n    path: ../CONTRACT.md\n    revision: {revision}\n")
        }
        None => "  parent_contract: null\n".to_owned(),
    };
    format!(
        "schema_version: 1\ncomponent:\n  requirements_revision: {requirements_revision}\n  contract_revision: {GENERATED_CONTRACT_REVISION}\n  design_revision: {GENERATED_DESIGN_REVISION}\n{parent}  revalidation:\n    state: current\n    checked_at: 2026-08-16T12:19:23Z\n    stale_since: null\n    causes: []\ntasks:{tasks}\n"
    )
}

fn copy_valid_component_artifacts(project: &TempDir, relative_path: &str) {
    let component = project.path().join("src").join(relative_path);
    fs::create_dir_all(&component).expect("create component");
    fs::copy(
        project.path().join("src/REQUIREMENTS.md"),
        component.join("REQUIREMENTS.md"),
    )
    .expect("copy requirements");
    fs::copy(
        project.path().join("src/CONTRACT.md"),
        component.join("CONTRACT.md"),
    )
    .expect("copy contract");
    fs::copy(
        project.path().join("src/DESIGN.md"),
        component.join("DESIGN.md"),
    )
    .expect("copy design");
    fs::copy(
        project.path().join("src/IMPL.md"),
        component.join("IMPL.md"),
    )
    .expect("copy docs");
}

#[test]
fn status_reports_a_current_initialized_project_in_json_yaml_and_markdown() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    let path = project.path().to_str().expect("UTF-8 project path");

    // Default: JSON, one lean summary row per component. Root-artifact
    // detail is verbose-only; the overview carries no validation data.
    let json = run_kvist(&["status", path]);
    assert!(json.status.success());
    assert!(json.stderr.is_empty());
    let value: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("default output is JSON");
    assert_eq!(value["command"], "status");
    assert_eq!(value["project_state"], "current");
    assert_eq!(value["component_root"], "src");
    assert_eq!(value["summary"]["components"].as_array().unwrap().len(), 1);
    assert_eq!(value["summary"]["components"][0]["path"], ".");
    assert_eq!(value["summary"]["components"][0]["state"], "current");
    assert!(value.get("detail").is_none(), "no verbose detail by default");
    assert!(value.get("root_artifacts").is_none());

    // YAML is a lossless conversion of the same value.
    let yaml = run_kvist(&["--format", "yaml", "status", path]);
    assert!(yaml.status.success());
    let parsed: serde_yaml::Value =
        serde_yaml::from_slice(&yaml.stdout).expect("YAML parses");
    assert_eq!(
        serde_json::to_value(parsed).expect("YAML round-trips"),
        value,
        "YAML must carry exactly the JSON data"
    );

    // Markdown renders the same row as a table plus a Mermaid diagram.
    let markdown = run_kvist(&["--format", "markdown", "status", path]);
    assert!(markdown.status.success());
    let text = String::from_utf8(markdown.stdout).expect("UTF-8 Markdown");
    assert!(text.starts_with("# Project Status"));
    assert!(text.contains("| . | current |"));
    assert!(text.contains("```mermaid"));

    // Verbose adds the exhaustive detail record to the same value.
    let verbose = run_kvist(&["status", "--verbose", path]);
    let detail: serde_json::Value =
        serde_json::from_slice(&verbose.stdout).expect("verbose JSON");
    assert_eq!(detail["summary"]["components"][0]["path"], ".");
    let artifacts: Vec<&str> = detail["detail"]["root_artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|artifact| artifact["path"].as_str().unwrap())
        .collect();
    assert_eq!(
        artifacts,
        vec![
            "kvist.toml",
            "VISION.md",
            "ARCHITECTURE.md",
            "ROOT_CONTRACT.md",
            "src/REQUIREMENTS.md",
            "src/CONTRACT.md",
            "src/DESIGN.md",
            "src/TODOS.yaml",
            "src/IMPL.md",
        ]
    );
    assert_eq!(
        detail["detail"]["components"][0]["artifacts"]
            .as_array()
            .unwrap()
            .len(),
        5
    );
    assert_eq!(detail["detail"]["components"][0]["revalidation_causes"], serde_json::json!([]));
    assert_eq!(detail["detail"]["components"][0]["recovery_blockers"], serde_json::json!([]));
    assert_eq!(detail["detail"]["discovery_error"], serde_json::Value::Null);
    assert_eq!(detail["detail"]["conversion"], serde_json::Value::Null);
    assert_eq!(
        detail["detail"]["guidance"],
        "project is ready for Phase 1 read-only commands"
    );
}

#[test]
fn status_surfaces_component_missing_unsupported_stale_and_blocked_states_without_writes() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");

    let missing = project.path().join("src/missing");
    fs::create_dir_all(&missing).expect("create incomplete component");
    fs::copy(
        project.path().join("src/REQUIREMENTS.md"),
        missing.join("REQUIREMENTS.md"),
    )
    .expect("copy requirements");

    copy_valid_component_artifacts(&project, "unsupported");
    fs::write(
        project.path().join("src/unsupported/TODOS.yaml"),
        "schema_version: 99\ntasks: []\n",
    )
    .expect("write unsupported queue");

    copy_valid_component_artifacts(&project, "stale");
    fs::write(
        project.path().join("src/stale/TODOS.yaml"),
        valid_queue(
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            Some(GENERATED_CONTRACT_REVISION),
            " []",
        ),
    )
    .expect("write stale queue");

    copy_valid_component_artifacts(&project, "parent-stale");
    fs::write(
        project.path().join("src/parent-stale/TODOS.yaml"),
        valid_queue(
            GENERATED_REQUIREMENTS_REVISION,
            Some("sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"),
            " []",
        ),
    )
    .expect("write parent-stale queue");

    fs::write(
        project.path().join("src/TODOS.yaml"),
        valid_queue(
            GENERATED_REQUIREMENTS_REVISION,
            None,
            r#"
  - id: investigate
    title: Investigate status fixture
    description: Preserve an actionable blocked task for status testing.
    context: Status must surface queue blockers without selecting work.
    purpose: Verify that blocked workflow evidence is visible.
    expected_outcome: The component report identifies the blocked queue.
    kind: test
    status: blocked
    depends_on: []
    requirements:
      - REQUIREMENTS.md#Project-status-inspection
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: Awaiting explicit product decision.
"#,
        ),
    )
    .expect("write blocked root queue");
    let before = fs::read(project.path().join("src/TODOS.yaml")).expect("read queue before");

    let output = run_kvist(&["status", project.path().to_str().expect("UTF-8 project path")]);
    assert!(output.status.success());
    assert!(output.stderr.is_empty());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).expect("JSON");
    let states: Vec<(&str, &str)> = value["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| {
            (
                row["path"].as_str().unwrap(),
                row["state"].as_str().unwrap(),
            )
        })
        .collect();
    assert!(states.contains(&(".", "blocked")));
    assert!(states.contains(&("missing", "missing")));
    assert!(states.contains(&("stale", "stale")));
    assert!(states.contains(&("parent-stale", "stale")));
    assert!(states.contains(&("unsupported", "unsupported-version")));
    // Revalidation causes are verbose detail, not overview data.
    let verbose = run_kvist(&[
        "status",
        "--verbose",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    let detail: serde_json::Value = serde_json::from_slice(&verbose.stdout).expect("verbose JSON");
    let stale = detail["detail"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|component| component["path"] == "stale")
        .expect("stale component");
    assert_eq!(
        stale["revalidation_causes"][0]["kind"],
        "component-requirements-revision-changed"
    );
    assert_eq!(stale["revalidation_causes"][0]["path"], "REQUIREMENTS.md");
    assert_eq!(
        stale["revalidation_causes"][0]["expected_revision"],
        "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
    );
    let parent = detail["detail"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|component| component["path"] == "parent-stale")
        .expect("parent-stale component");
    assert_eq!(
        parent["revalidation_causes"][0]["kind"],
        "parent-contract-revision-changed"
    );
    assert_eq!(parent["revalidation_causes"][0]["path"], "../CONTRACT.md");
    assert_eq!(
        fs::read(project.path().join("src/TODOS.yaml")).expect("read queue after"),
        before
    );
}

#[test]
#[cfg(unix)]
fn status_escapes_control_characters_in_text_component_paths() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    copy_valid_component_artifacts(&project, "stale\nforged");
    fs::write(
        project.path().join("src/stale\nforged/TODOS.yaml"),
        valid_queue(
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            Some(GENERATED_CONTRACT_REVISION),
            " []",
        ),
    )
    .expect("write stale queue");

    // JSON encodes the control character; Markdown escapes it as a
    // literal so a forged newline cannot split a table row.
    let json = run_kvist(&["status", project.path().to_str().expect("UTF-8 project path")]);
    assert!(json.status.success());
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).expect("JSON");
    assert!(value["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["path"] == "stale\nforged" && row["state"] == "stale"));
    let markdown = run_kvist(&[
        "--format",
        "markdown",
        "status",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    assert!(markdown.status.success());
    let text = String::from_utf8(markdown.stdout).expect("UTF-8 Markdown");
    // A newline in a path renders as `<br>`, never as a row break.
    assert!(text.contains("| stale<br>forged | stale |"), "{text}");
    assert!(!text.contains("| stale\nforged |"), "{text}");
}

#[test]
fn status_filters_components_and_artifacts() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");

    // Let's create an unfinished (stale) component
    copy_valid_component_artifacts(&project, "stale-comp");
    fs::write(
        project.path().join("src/stale-comp/TODOS.yaml"),
        valid_queue(
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            Some(GENERATED_CONTRACT_REVISION),
            " []",
        ),
    )
    .expect("write stale queue");

    let path = project.path().to_str().expect("UTF-8 project path");
    // 1. Default: both components in the summary; artifact detail is
    //    verbose-only.
    let default_output = run_kvist(&["status", path]);
    assert!(default_output.status.success());
    let default: serde_json::Value = serde_json::from_slice(&default_output.stdout).unwrap();
    let paths: Vec<&str> = default["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec![".", "stale-comp"]);

    // 2. --only-documents filters the verbose artifact listing.
    let documents = run_kvist(&["status", "--verbose", "--only-documents", path]);
    let documents: serde_json::Value = serde_json::from_slice(&documents.stdout).unwrap();
    let artifacts: Vec<&str> = documents["detail"]["components"][0]["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|artifact| artifact["path"].as_str().unwrap())
        .collect();
    assert_eq!(artifacts, vec!["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md"]);

    // 3. --only-impls keeps only IMPL.md and drops revalidation causes.
    let impls = run_kvist(&["status", "--verbose", "--only-impls", path]);
    let impls: serde_json::Value = serde_json::from_slice(&impls.stdout).unwrap();
    let artifacts: Vec<&str> = impls["detail"]["components"][0]["artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|artifact| artifact["path"].as_str().unwrap())
        .collect();
    assert_eq!(artifacts, vec!["IMPL.md"]);
    assert_eq!(
        impls["detail"]["components"][0]["revalidation_causes"],
        serde_json::json!([])
    );

    // 4. --unfinished omits the finished root component.
    let unfinished = run_kvist(&["status", "--unfinished", path]);
    let unfinished: serde_json::Value = serde_json::from_slice(&unfinished.stdout).unwrap();
    let paths: Vec<&str> = unfinished["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, vec!["stale-comp"]);

    // 5. The same filters apply to the Markdown rendering.
    let markdown = run_kvist(&["--format", "markdown", "status", "--unfinished", path]);
    let text = String::from_utf8(markdown.stdout).unwrap();
    assert!(text.contains("| stale-comp | stale |"), "{text}");
    assert!(!text.contains("| . | current |"), "{text}");
}

#[test]
fn status_transparent_namespace_parent_contract() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");

    // Let's create a transparent layout: ordinary/component
    let component_dir = project.path().join("src/ordinary/component");
    fs::create_dir_all(&component_dir).expect("create component");
    fs::copy(
        project.path().join("src/REQUIREMENTS.md"),
        component_dir.join("REQUIREMENTS.md"),
    )
    .expect("copy requirements");
    fs::copy(
        project.path().join("src/CONTRACT.md"),
        component_dir.join("CONTRACT.md"),
    )
    .expect("copy contract");
    fs::copy(
        project.path().join("src/DESIGN.md"),
        component_dir.join("DESIGN.md"),
    )
    .expect("copy design");
    fs::copy(
        project.path().join("src/IMPL.md"),
        component_dir.join("IMPL.md"),
    )
    .expect("copy docs");

    // The child records the root contract through a transparent directory.
    let child_queue = valid_queue(
        GENERATED_REQUIREMENTS_REVISION,
        Some(GENERATED_CONTRACT_REVISION),
        " []",
    )
    .replace("path: ../CONTRACT.md", "path: ../../CONTRACT.md");
    fs::write(component_dir.join("TODOS.yaml"), child_queue).expect("write queue");

    let path = project.path().to_str().expect("UTF-8 project path");
    let output = run_kvist(&["status", path]);
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let states: Vec<(&str, &str)> = value["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["path"].as_str().unwrap(), row["state"].as_str().unwrap()))
        .collect();
    assert!(states.contains(&(".", "current")));
    assert!(states.contains(&("ordinary/component", "current")));

    // Modify the root contract to trigger parent-contract staleness.
    let root_contract_path = project.path().join("src/CONTRACT.md");
    let mut contents = fs::read_to_string(&root_contract_path).expect("read root contract");
    contents.push_str("\n\n<!-- dynamic change -->\n");
    fs::write(&root_contract_path, contents).expect("modify root contract");

    let verbose = run_kvist(&["status", "--verbose", path]);
    let detail: serde_json::Value = serde_json::from_slice(&verbose.stdout).unwrap();
    let child = detail["detail"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .find(|component| component["path"] == "ordinary/component")
        .expect("child component");
    assert_eq!(child["state"], "stale");
    assert_eq!(
        child["revalidation_causes"][0]["kind"],
        "parent-contract-revision-changed"
    );
    assert_eq!(child["revalidation_causes"][0]["path"], "../../CONTRACT.md");
}

#[test]
fn status_attributes_contract_and_design_changes_independently() {
    for (filename, cause) in [
        ("CONTRACT.md", "component-contract-revision-changed"),
        ("DESIGN.md", "component-design-revision-changed"),
    ] {
        let project = TempDir::new().expect("project");
        initialize(project.path()).expect("initialize");
        let path = project.path().join("src").join(filename);
        let mut contents = fs::read_to_string(&path).expect("read component document");
        contents.push_str("\n\n<!-- changed -->\n");
        fs::write(path, contents).expect("change component document");

        let output = run_kvist(&[
            "status",
            "--verbose",
            project.path().to_str().expect("UTF-8 project path"),
        ]);
        assert!(output.status.success());
        let detail: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let root = &detail["detail"]["components"][0];
        assert_eq!(root["revalidation_causes"][0]["kind"], cause);
        assert_eq!(root["revalidation_causes"][0]["path"], filename);
    }
}

#[test]
fn parent_requirements_and_design_do_not_stale_a_child() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    copy_valid_component_artifacts(&project, "child");
    fs::write(
        project.path().join("src/child/TODOS.yaml"),
        valid_queue(
            GENERATED_REQUIREMENTS_REVISION,
            Some(GENERATED_CONTRACT_REVISION),
            " []",
        ),
    )
    .expect("write child queue");

    for filename in ["REQUIREMENTS.md", "DESIGN.md"] {
        let path = project.path().join("src").join(filename);
        let mut contents = fs::read_to_string(&path).expect("read parent document");
        contents.push_str("\n\n<!-- parent-internal change -->\n");
        fs::write(path, contents).expect("change parent document");
    }

    let output = run_kvist(&["status", project.path().to_str().expect("UTF-8 project path")]);
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let states: Vec<(&str, &str)> = value["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (row["path"].as_str().unwrap(), row["state"].as_str().unwrap()))
        .collect();
    assert!(states.contains(&(".", "stale")));
    assert!(states.contains(&("child", "current")));
}

#[test]
fn status_markdown_reports_one_row_per_component_and_default_is_json() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    let path = project.path().to_str().expect("UTF-8 project path");

    // Markdown: one table row per component, plus a Mermaid diagram.
    let markdown = run_kvist(&["--format", "markdown", "status", path]);
    assert!(markdown.status.success());
    let text = String::from_utf8(markdown.stdout).expect("UTF-8 Markdown");
    assert!(text.starts_with("# Project Status"));
    assert!(text.contains("| Component | State | Done | Ready | In progress | Stuck | Ask | Next |"));
    assert!(text.contains("| . | current | 0/0 | 0 | 0 | 0 | 0 | - |"), "{text}");
    assert!(text.contains("```mermaid"));

    // The default is JSON, not Markdown.
    let default = run_kvist(&["status", path]);
    assert!(default.status.success());
    let value: serde_json::Value = serde_json::from_slice(&default.stdout).expect("default is JSON");
    assert_eq!(value["summary"]["components"].as_array().unwrap().len(), 1);
    assert_eq!(value["summary"]["components"][0]["path"], ".");
    assert_eq!(value["summary"]["components"][0]["total"], 0);
}

#[test]
fn status_details_list_changed_documents_with_revisions_and_diff_hint() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    let design = project.path().join("src").join("DESIGN.md");
    let mut contents = fs::read_to_string(&design).expect("read design");
    contents.push_str("\n\n<!-- changed -->\n");
    fs::write(design, contents).expect("change design");
    let path = project.path().to_str().expect("UTF-8 project path");

    // Verbose JSON carries the changed document with both revisions.
    let verbose = run_kvist(&["status", "--verbose", path]);
    let detail: serde_json::Value = serde_json::from_slice(&verbose.stdout).unwrap();
    let cause = &detail["detail"]["components"][0]["revalidation_causes"][0];
    assert_eq!(cause["path"], "DESIGN.md");
    assert_ne!(cause["expected_revision"], cause["observed_revision"]);
    assert!(cause["expected_revision"].as_str().unwrap().starts_with("sha256:"));

    // Markdown renders the same cause as a table plus a diff hint.
    let markdown = run_kvist(&["--format", "markdown", "status", "--verbose", path]);
    assert!(markdown.status.success());
    let text = String::from_utf8(markdown.stdout).expect("UTF-8 Markdown");
    assert!(text.contains("## Component: ."), "{text}");
    assert!(text.contains("| DESIGN.md | component-design-revision-changed |"), "{text}");
    assert!(text.contains("git diff HEAD -- src/DESIGN.md"), "{text}");
    assert!(text.contains("kvist component accept"), "{text}");

    let validation = run_kvist(&[
        "--json",
        "validate",
        "--component",
        ".",
        project.path().to_str().unwrap(),
    ]);
    assert_eq!(validation.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_slice(&validation.stderr).unwrap();
    assert_eq!(report["valid"], false);
    let cause = &report["components"][0]["revalidation_causes"][0];
    assert_eq!(cause["path"], "DESIGN.md");
    assert_ne!(cause["expected_revision"], cause["observed_revision"]);
}

#[test]
fn status_blocked_details_list_reasons_and_exact_next_commands() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");

    fs::write(
        project.path().join("src/TODOS.yaml"),
        valid_queue(
            GENERATED_REQUIREMENTS_REVISION,
            None,
            r#"
  - id: dep-task
    title: Dependency task
    description: A pending dependency for a blocked task.
    context: Fixture for blocked guidance.
    purpose: Keep one dependency incomplete.
    expected_outcome: A blocked task with an incomplete dependency chain.
    kind: test
    status: pending
    depends_on: []
    requirements:
      - REQUIREMENTS.md#Project-status-inspection
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: null
    recovery_state: null
  - id: blocked-ready
    title: Blocked ready task
    description: A blocked task whose dependency chain is completed.
    context: Fixture for blocked guidance.
    purpose: Verify the run next-command.
    expected_outcome: The report offers task run for this task.
    kind: test
    status: blocked
    depends_on: []
    requirements:
      - REQUIREMENTS.md#Project-status-inspection
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: missing test-command policy for component `x`. Please define a command for it in `kvist.toml` under `[test_policy]` and approve it
    recovery_state: null
  - id: blocked-waiting
    title: Blocked waiting task
    description: A blocked task whose dependency chain is not completed.
    context: Fixture for blocked guidance.
    purpose: Verify the transition next-command.
    expected_outcome: The report offers task transition pending for this task.
    kind: test
    status: blocked
    depends_on:
      - dep-task
    requirements:
      - REQUIREMENTS.md#Project-status-inspection
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: Waiting on dep-task.
    recovery_state: null
  - id: paused
    title: Paused task
    description: An awaiting-decision task.
    context: Fixture for blocked guidance.
    purpose: Verify decision visibility.
    expected_outcome: The report lists the decision with a help pointer.
    kind: test
    status: awaiting-decision
    depends_on: []
    requirements:
      - REQUIREMENTS.md#Project-status-inspection
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: Awaiting decision on product direction.
    recovery_state: null
"#,
        ),
    )
    .expect("write fixture queue");

    let path = project.path().to_str().expect("UTF-8 project path");

    // Level 1: one row, counts only (2 stuck, 1 ask); no reasons.
    let level1 = run_kvist(&["status", path]);
    assert!(level1.status.success());
    let value: serde_json::Value = serde_json::from_slice(&level1.stdout).unwrap();
    let row = &value["summary"]["components"][0];
    assert_eq!(row["path"], ".");
    assert_eq!(row["state"], "blocked");
    assert_eq!(row["stuck_count"], 2);
    assert_eq!(row["ask_count"], 1);
    assert!(value["summary"]["attention"].as_array().unwrap().is_empty());

    // Level 2: unfinished tasks with first-line reasons, plus
    // attention items with the exact next command.
    let level2 = run_kvist(&["status", ".", "--project", path]);
    assert!(level2.status.success());
    let value: serde_json::Value = serde_json::from_slice(&level2.stdout).unwrap();
    let row = &value["summary"]["components"][0];
    let tasks: Vec<&str> = row["tasks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|task| task["task"].as_str().unwrap())
        .collect();
    assert_eq!(tasks, vec!["dep-task", "blocked-ready", "blocked-waiting", "paused"]);
    let attention = value["summary"]["attention"].as_array().unwrap();
    assert_eq!(attention.len(), 3);
    assert_eq!(attention[0]["task"], "blocked-ready");
    assert_eq!(
        attention[0]["reason"],
        "missing test-command policy for component `x`. Please define a command for it in `kvist.toml` under `[test_policy]` and approve it"
    );
    assert_eq!(attention[0]["next"], "kvist status . blocked-ready");
    assert_eq!(attention[2]["task"], "paused");
    assert_eq!(attention[2]["next"], "kvist decision . show paused");

    // Verbose Markdown renders the full reasons and the exact
    // next commands, in the same data.
    let verbose = run_kvist(&["--format", "markdown", "status", "--verbose", path]);
    assert!(verbose.status.success());
    let text = String::from_utf8(verbose.stdout).expect("UTF-8 Markdown");
    assert!(text.contains("missing test-command policy for component"), "{text}");
    assert!(text.contains("kvist task transition . blocked-ready pending"), "{text}");
    assert!(text.contains("kvist task transition . blocked-waiting pending (1 dependency task incomplete)"), "{text}");
    assert!(text.contains("kvist decision . show paused"), "{text}");
    assert!(text.contains("Awaiting decision on product direction."), "{text}");
    // The full reason is shown, not truncated with an ellipsis.
    assert!(!text.contains("…"), "{text}");

    // The scoped Markdown view carries the same counts as the table.
    let scoped = run_kvist(&["--format", "markdown", "status", ".", "--project", path]);
    assert!(scoped.status.success());
    let text = String::from_utf8(scoped.stdout).unwrap();
    assert!(text.contains("| . | blocked |"), "{text}");
    assert!(text.contains("blocked-ready"), "{text}");
}

#[test]
fn status_reports_next_step_for_unsupported_version() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");

    copy_valid_component_artifacts(&project, "unsupported");
    fs::write(
        project.path().join("src/unsupported/TODOS.yaml"),
        "schema_version: 99\ntasks: []\n",
    )
    .expect("write unsupported queue");

    let output = run_kvist(&["status", project.path().to_str().expect("UTF-8 project path")]);
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert!(value["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["path"] == "unsupported" && row["state"] == "unsupported-version"));

    let markdown = run_kvist(&[
        "--format",
        "markdown",
        "status",
        "--verbose",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    assert!(markdown.status.success());
    let text = String::from_utf8(markdown.stdout).unwrap();
    assert!(text.contains("## Component: unsupported"), "{text}");
    assert!(text.contains("**State:** unsupported-version"), "{text}");
    assert!(text.contains("kvist doctor"), "{text}");
}

#[test]
fn status_names_invalid_queue_defect_and_validate_explains_it() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");

    fs::write(
        project.path().join("src/TODOS.yaml"),
        valid_queue(
            GENERATED_REQUIREMENTS_REVISION,
            None,
            r#"
  - id: investigate
    title: Investigate status fixture
    description: Preserve an unsorted requirement list for status testing.
    context: Status must name the defect and the repair command.
    purpose: Verify that the project-level invalid state is explained.
    expected_outcome: The overview names the queue defect and offers kvist repair.
    kind: test
    status: pending
    depends_on: []
    requirements:
      - REQUIREMENTS.md#Project-status-inspection
      - CONTRACT.md#Provided-interfaces
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: null
    recovery_state: null
"#,
        ),
    )
    .expect("write unsorted queue");

    // Status reports the state; the defect itself is validate's job.
    let output = run_kvist(&["status", project.path().to_str().expect("UTF-8 project path")]);
    assert!(output.status.success());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["project_state"], "invalid");
    assert!(value["summary"]["components"]
        .as_array()
        .unwrap()
        .iter()
        .any(|row| row["path"] == "." && row["state"] == "invalid"));

    let validation = run_kvist(&["validate", project.path().to_str().unwrap()]);
    assert_eq!(validation.status.code(), Some(1));
    let report = String::from_utf8(validation.stderr).unwrap();
    assert!(report.contains("must be lexically sorted and duplicate-free"), "{report}");
}

#[test]
fn status_inspection_preserves_checkpoint_and_fence_diagnostics() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    let path = project.path().join("src/TODOS.yaml");
    let source = fs::read_to_string(&path).expect("read queue");
    // A pending task whose id has no delivery-item stem is unassigned, which
    // the dispatch-time checkpoint inspection must report as its blocker.
    let mut queue = maerg::task_queue::parse(&source).expect("parse queue");
    let timestamp: maerg::task_queue::Timestamp =
        serde_json::from_str("\"2026-11-04T08:54:29Z\"").expect("timestamp");
    let task = maerg::task_queue::Task {
        item: None,
        id: "unassigned-work".into(),
        title: "Unassigned checkpoint item".into(),
        description: "Exercise the unassigned-item checkpoint diagnostic.".into(),
        context: "Read-only status fixture.".into(),
        purpose: "Verify the checkpoint blocker survives observation reuse.".into(),
        expected_outcome: "The blocker is reported with its exact task id.".into(),
        regression_tests: Vec::new(),
        required_read_paths: Vec::new(),
        kind: maerg::task_queue::TaskKind::Implementation,
        status: maerg::task_queue::TaskStatus::Pending,
        depends_on: vec![],
        requirements: vec!["REQUIREMENTS.md#Task-selection-and-state-updates".into()],
        timestamps: maerg::task_queue::TaskTimestamps {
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
    queue.tasks.push(task);
    fs::write(
        &path,
        maerg::task_queue::serialize(&queue).expect("serialize queue"),
    )
    .expect("write queue");

    for args in [
        &["init", "--quiet", "--template="][..],
        &["add", "--all"],
        &[
            "-c",
            "user.name=Kvist Status",
            "-c",
            "user.email=tests@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
            "commit",
            "--quiet",
            "-m",
            "track status fixture",
        ],
    ] {
        let git = Command::new("git")
            .current_dir(project.path())
            .args(args)
            .output()
            .expect("run git for status fixture");
        assert!(git.status.success(), "{args:?}: {:?}", git);
    }

    let before = fs::read(&path).expect("queue before status");
    // Level 1 names the checkpoint label; verbose JSON carries the
    // structured blocker with its exact task id; Markdown renders
    // the same record.
    let level1 = run_kvist(&["status", project.path().to_str().expect("UTF-8 project path")]);
    assert!(level1.status.success());
    let value: serde_json::Value = serde_json::from_slice(&level1.stdout).unwrap();
    assert_eq!(
        value["summary"]["components"][0]["checkpoint"]["blocker"],
        "Checkpoint blocked: unassigned task"
    );
    let verbose = run_kvist(&[
        "status",
        "--verbose",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    let detail: serde_json::Value = serde_json::from_slice(&verbose.stdout).unwrap();
    let checkpoint = &detail["detail"]["components"][0]["checkpoint"];
    assert_eq!(checkpoint["blocker"]["kind"], "unassigned_item");
    assert_eq!(checkpoint["blocker"]["task_id"], "unassigned-work");
    let markdown = run_kvist(&[
        "--format",
        "markdown",
        "status",
        "--verbose",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    let text = String::from_utf8(markdown.stdout).unwrap();
    assert!(text.contains("Checkpoint blocked: unassigned task"), "{text}");
    assert!(text.contains("unassigned-work"), "{text}");

    let attempts = project.path().join("src/.kvist-attempts");
    fs::create_dir(&attempts).expect("create attempts directory");
    let journal = attempts.join("acceptance-retired.jsonl");
    fs::write(&journal, "{}\n").expect("write unmatched task journal");
    for args in [
        &["status"][..],
        &["--format", "markdown", "status"][..],
        &["--format", "yaml", "status"][..],
    ] {
        let mut invocation = args.to_vec();
        invocation.push(project.path().to_str().expect("UTF-8 project path"));
        let output = run_kvist(&invocation);
        assert!(output.status.success(), "{output:?}");
        let report = String::from_utf8(output.stdout).unwrap();
        assert!(report.contains("acceptance-retired.jsonl"), "{report}");
        assert!(report.contains("unmatched retained attempt"), "{report}");
    }
    assert_eq!(fs::read(&path).expect("queue after status"), before);
    assert_eq!(
        fs::read_to_string(journal).expect("retained journal"),
        "{}\n"
    );
}

/// An uninitialized project tells the user to initialize, with the missing
/// artifacts listed in every report format.
#[test]
fn status_reports_uninitialized_project_action() {
    let project = TempDir::new().expect("project");
    let path = project.path().to_str().expect("UTF-8 project path");

    let json = run_kvist(&["status", path]);
    assert!(json.status.success());
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(value["project_state"], "uninitialized");

    // Verbose detail names the missing root artifacts and guidance.
    let verbose = run_kvist(&["status", "--verbose", path]);
    let detail: serde_json::Value = serde_json::from_slice(&verbose.stdout).unwrap();
    assert!(detail["detail"]["root_artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|artifact| artifact["path"] == "kvist.toml" && artifact["status"] == "missing"));
    assert!(detail["detail"]["guidance"]
        .as_str()
        .unwrap()
        .contains("kvist init"));

    let markdown = run_kvist(&["--format", "markdown", "status", "--verbose", path]);
    assert!(markdown.status.success());
    let text = String::from_utf8(markdown.stdout).unwrap();
    assert!(text.contains("**State:** uninitialized"), "{text}");
    assert!(text.contains("| kvist.toml | missing |"), "{text}");
}

#[test]
fn status_verbose_reports_root_artifact_diagnostics() {
    let project = TempDir::new().expect("project");
    initialize(project.path()).expect("initialize");
    fs::write(project.path().join("VISION.md"), "# Not a Kvist vision\n").expect("corrupt vision");

    let output = run_kvist(&[
        "status",
        "--verbose",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    assert!(output.status.success());
    let detail: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(detail["project_state"], "invalid");
    assert_eq!(detail["detail"]["root_diagnostic"], serde_json::Value::Null);
    let vision = detail["detail"]["root_artifacts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|artifact| artifact["path"] == "VISION.md")
        .expect("VISION.md artifact");
    assert_eq!(
        vision["status"],
        "invalid (line 1 must be `<!-- kvist-vision-version: <positive integer> -->`)"
    );

    // Markdown renders the same root-artifact table.
    let markdown = run_kvist(&[
        "--format",
        "markdown",
        "status",
        "--verbose",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    let text = String::from_utf8(markdown.stdout).unwrap();
    assert!(text.contains("| VISION.md | invalid (line 1 must be"), "{text}");
}
