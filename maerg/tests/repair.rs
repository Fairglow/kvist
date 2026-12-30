use std::{
    fs,
    path::Path,
    process::{Command, Output},
};

use maerg::init::initialize;
use tempfile::TempDir;

const GENERATED_REQUIREMENTS_REVISION: &str =
    "sha256:bd53663c2dc76fdcbe58b111c0174a7550a3e3fe773a1c3e4a14196c1089dfa0";

fn run_kvist(arguments: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_kvist"))
        .args(arguments)
        .output()
        .expect("run kvist command")
}

/// Parse the canonical JSON `repair` emits: on stdout when the
/// report is complete, on stderr when it is not. The CLI never
/// renders human text; the data the old text assertions checked
/// lives in `state_before`/`state_after`, `queues[].outcome`, and
/// `remaining`.
fn repair_json(output: &Output) -> serde_json::Value {
    let text = if output.status.success() {
        String::from_utf8_lossy(&output.stdout)
    } else {
        String::from_utf8_lossy(&output.stderr)
    };
    serde_json::from_str(text.trim())
        .unwrap_or_else(|error| panic!("repair output is not one JSON value ({error}): {text}"))
}

fn queue_outcome(report: &serde_json::Value, path: &str) -> Option<String> {
    report["queues"]
        .as_array()?
        .iter()
        .find(|queue| queue["path"].as_str() == Some(path))
        .and_then(|queue| queue["outcome"].as_str().map(str::to_owned))
}

fn valid_queue(requirements_revision: &str, tasks: &str) -> String {
    format!(
        "schema_version: 1\ncomponent:\n  requirements_revision: {requirements_revision}\n  contract_revision: sha256:5b1ca85f5cf281a47758174810ce1feb11d2a399a7aab2c965f99ba00abb27de\n  design_revision: sha256:6d6579ce1b018dce3b34e87afd72b494d27692ada8d54003b0a10ecd74abed17\n  parent_contract: null\n  revalidation:\n    state: current\n    checked_at: 2026-08-16T12:19:23Z\n    stale_since: null\n    causes: []\ntasks:{tasks}\n"
    )
}

fn unsorted_queue() -> String {
    valid_queue(
        GENERATED_REQUIREMENTS_REVISION,
        r#"
  - id: investigate
    title: Investigate repair fixture
    description: Preserve an unsorted requirement list for repair testing.
    context: Repair must canonicalize the queue.
    purpose: Verify the defined set-list rewrite.
    expected_outcome: The queue is sorted and duplicate-free.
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
    )
}

fn initialized_with(path: &Path, queue: &str) {
    initialize(path).expect("initialize");
    fs::write(path.join("src/TODOS.yaml"), queue).expect("write queue");
}

#[test]
fn repair_canonicalizes_an_unsorted_queue_and_recovers_the_project() {
    let project = TempDir::new().expect("project");
    let queue_path = project.path().join("src/TODOS.yaml");
    initialized_with(project.path(), &unsorted_queue());
    let before = fs::read_to_string(&queue_path).expect("read queue");

    let output = run_kvist(&[
        "repair",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    assert!(
        output.status.success(),
        "{:?}",
        String::from_utf8_lossy(&output.stderr)
    );
    let report = repair_json(&output);
    assert_eq!(report["state_before"], "invalid");
    assert_eq!(report["state_after"], "current");
    assert_eq!(
        queue_outcome(&report, "src/TODOS.yaml").as_deref(),
        Some("repaired")
    );
    assert!(report["remaining"].as_array().is_some_and(Vec::is_empty));
    assert_ne!(
        fs::read_to_string(&queue_path).expect("re-read queue"),
        before
    );

    // The rewritten queue is canonical: a second repair changes nothing.
    let canonical = fs::read_to_string(&queue_path).expect("read canonical queue");
    let second = run_kvist(&[
        "repair",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    assert!(second.status.success());
    let report = repair_json(&second);
    assert_eq!(report["state_before"], "current");
    assert_eq!(report["state_after"], "current");
    assert_eq!(
        queue_outcome(&report, "src/TODOS.yaml").as_deref(),
        Some("unchanged")
    );
    assert_eq!(
        fs::read_to_string(&queue_path).expect("re-read canonical queue"),
        canonical
    );
}

#[test]
fn repair_dry_run_reports_without_writing() {
    let project = TempDir::new().expect("project");
    let queue_path = project.path().join("src/TODOS.yaml");
    initialized_with(project.path(), &unsorted_queue());
    let before = fs::read(&queue_path).expect("read queue");

    let output = run_kvist(&[
        "repair",
        "--dry-run",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    assert!(
        !output.status.success(),
        "dry run must fail while the defect remains"
    );
    let report = repair_json(&output);
    assert_eq!(report["dry_run"], true);
    assert_eq!(
        queue_outcome(&report, "src/TODOS.yaml").as_deref(),
        Some("would-repair")
    );
    // The proposed repair is planned for the queue, and the
    // defect itself is reported in `remaining` with its reason.
    assert!(
        report["plan"].as_array().is_some_and(|plan| plan
            .iter()
            .any(|operation| operation["path"].as_str() == Some("src/TODOS.yaml"))),
        "plan covers the queue: {report}"
    );
    let remaining = report["remaining"]
        .as_array()
        .map(|entries| {
            entries
                .iter()
                .map(|entry| {
                    format!(
                        "{}: {}",
                        entry["path"].as_str().unwrap_or_default(),
                        entry["status"].as_str().unwrap_or_default()
                    )
                })
                .collect::<Vec<_>>()
                .join(" ")
        })
        .unwrap_or_default();
    assert!(
        remaining.contains("must be lexically sorted and duplicate-free"),
        "remaining: {remaining}"
    );
    assert!(
        report["remaining"]
            .as_array()
            .is_some_and(|remaining| !remaining.is_empty()),
        "dry run leaves the defect in `remaining`: {report}"
    );
    assert_eq!(fs::read(&queue_path).expect("re-read queue"), before);
}

#[test]
fn repair_leaves_a_valid_noncanonical_queue_untouched() {
    let project = TempDir::new().expect("project");
    let queue_path = project.path().join("src/TODOS.yaml");
    // Valid (parses) but not byte-canonical: flow lists and unquoted scalars.
    let noncanonical = valid_queue(
        GENERATED_REQUIREMENTS_REVISION,
        r#"
  - id: investigate
    title: Investigate repair fixture
    description: Preserve a valid non-canonical queue for repair testing.
    context: Repair must not rewrite queues that already parse.
    purpose: Keep repairs surgical.
    expected_outcome: The queue is reported and left untouched.
    kind: test
    status: pending
    depends_on: []
    requirements: ["CONTRACT.md#Provided-interfaces"]
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: null
    recovery_state: null
"#,
    );
    initialized_with(project.path(), &noncanonical);
    let before = fs::read(&queue_path).expect("read queue");

    let output = run_kvist(&[
        "repair",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    assert!(output.status.success());
    let report = repair_json(&output);
    assert_eq!(report["state_before"], "current");
    assert_eq!(report["state_after"], "current");
    assert_eq!(
        queue_outcome(&report, "src/TODOS.yaml").as_deref(),
        Some("non-canonical")
    );
    assert_eq!(fs::read(&queue_path).expect("re-read queue"), before);
}

#[test]
fn repair_refuses_a_fenced_queue() {
    let project = TempDir::new().expect("project");
    let queue_path = project.path().join("src/TODOS.yaml");
    let fenced = valid_queue(
        GENERATED_REQUIREMENTS_REVISION,
        r#"
  - id: seed
    title: Seed test task
    description: A completed test predecessor.
    context: Fixture for fenced repair.
    purpose: Keep the lifecycle chain complete.
    expected_outcome: The implementation task has a completed test predecessor.
    kind: test
    status: completed
    depends_on: []
    requirements:
      - REQUIREMENTS.md#Project-status-inspection
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: 2026-08-16T12:19:23Z
    blocked_reason: null
    recovery_state: null
  - id: fenced-task
    title: Fenced implementation task
    description: An in-progress task with a fenced attempt and unsorted requirements.
    context: Repair must not rewrite a fenced queue.
    purpose: Keep recovery authority exclusive to kvist task recover.
    expected_outcome: The queue is reported fenced and left untouched.
    kind: implementation
    status: in-progress
    depends_on:
      - seed
    requirements:
      - REQUIREMENTS.md#Project-status-inspection
      - CONTRACT.md#Provided-interfaces
    timestamps:
      created_at: 2026-08-16T12:19:23Z
      updated_at: 2026-08-16T12:19:23Z
      completed_at: null
    blocked_reason: null
    recovery_state:
      state: fenced
      attempt_id: attempt-0001
      reason: runner descriptor failed before launch
"#,
    );
    initialized_with(project.path(), &fenced);
    let before = fs::read(&queue_path).expect("read queue");

    let output = run_kvist(&[
        "repair",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    assert!(
        !output.status.success(),
        "fenced defect remains; repair must fail"
    );
    let report = repair_json(&output);
    assert_eq!(
        queue_outcome(&report, "src/TODOS.yaml").as_deref(),
        Some("fenced")
    );
    let detail = report["queues"]
        .as_array()
        .and_then(|queues| {
            queues
                .iter()
                .find(|queue| queue["path"].as_str() == Some("src/TODOS.yaml"))
                .and_then(|queue| queue["detail"].as_str())
        })
        .unwrap_or_default();
    assert!(
        detail.contains("kvist task recover"),
        "fenced detail names the recovery command: {detail}"
    );
    assert_eq!(fs::read(&queue_path).expect("re-read queue"), before);
}

#[test]
fn repair_reports_an_unparseable_queue_without_guessing() {
    let project = TempDir::new().expect("project");
    let queue_path = project.path().join("src/TODOS.yaml");
    initialized_with(project.path(), "schema_version: 1\ntasks: [broken\n");
    let before = fs::read(&queue_path).expect("read queue");

    let output = run_kvist(&[
        "repair",
        project.path().to_str().expect("UTF-8 project path"),
    ]);
    assert!(
        !output.status.success(),
        "unparseable queue cannot be repaired"
    );
    let report = repair_json(&output);
    assert_eq!(
        queue_outcome(&report, "src/TODOS.yaml").as_deref(),
        Some("unparseable")
    );
    assert_eq!(fs::read(&queue_path).expect("re-read queue"), before);
}
