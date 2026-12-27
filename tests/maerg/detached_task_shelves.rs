use serde_json::{Value, json};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    net::{SocketAddr, TcpListener, TcpStream},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::{Command, Output},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

const FIRST: &str = "first-shelf";
const SECOND: &str = "second-shelf";
const TRACKED: &str = "src/src/first.txt";
const ADDED: &str = "src/src/first-added.txt";
const PEER: &str = "src/src/second.txt";
const IMPL: &str = "src/IMPL.md";
const QUEUE: &str = "src/TODOS.yaml";
const ORIGINAL: &str = "committed fixture baseline\n";
const TRACKED_EDIT: &str = "private fixture tracked edit\n";
const ADDED_EDIT: &str = "private fixture new file\n";
const PEER_EDIT: &str = "independent fixture result\n";
const HANDOFF_CHANGE: &str = "Identify the approved sample with its owner.";
const HANDOFF_EXAMPLE: &str = "Ask the fixture maintainer for the sample identifier.";
const HANDOFF_CHECK: &str = "Confirm the identifier before editing the fixture.";
const PHASES: [(&str, &str); 5] = [
    ("implement-code", "implementation"),
    ("contract-tests", "contract-test"),
    ("source-review", "source-review"),
    ("security-audit", "security-audit"),
    ("compliance-review", "compliance-review"),
];

#[test]
fn contract_detached_task_shelves_does_not_expose_storage_in_status() {
    let gateway = Gateway::start();
    let project = Project::new(&gateway.address.to_string());
    enable_shelves(&project);
    let original = project.read(QUEUE);
    let changed = original.replacen(
        "Exercise the detached task checkpoint contract.",
        "The planned work changed without a commit.",
        1,
    );
    assert_ne!(original, changed);
    project.write(QUEUE, &changed);
    let before = project.snapshot();

    for args in [
        &["status"][..],
        &["status", "src"],
        &["--json", "status", "src"],
    ] {
        assert_no_shelf_status(&project.run(args));
    }
    let run = project.checked(&["task", "run"]);
    assert!(run.contains("Skipped component"), "{run}");
    assert!(
        run.contains("task definitions or component revisions changed"),
        "{run}"
    );
    assert_eq!(project.snapshot(), before);
    assert_eq!(gateway.turns(), 0);
}

#[test]
fn contract_detached_deferred_attempt_is_parked_without_stopping_independent_work() {
    let gateway = Gateway::start_with(FirstImplementation::ReadOutside);
    let project = Project::new(&gateway.address.to_string());
    enable_shelves(&project);
    let output = project.checked(&["task", "run", "src"]);
    assert!(output.contains("pending (attempt deferred)"), "{output}");
    project.assert_phase(FIRST, "implement-code", "pending", &output);
    assert!(
        project
            .journal(FIRST, "implement-code")
            .contains("\"deferred\":true")
    );
    assert_no_shelf_status(&project.run(&["status", "src"]));
    assert_eq!(project.read(TRACKED), ORIGINAL);

    project.assert_phase(SECOND, "implement-code", "completed", &output);
    assert_eq!(project.read(PEER), PEER_EDIT);
    assert_eq!(project.read(TRACKED), ORIGINAL);
}

#[test]
fn contract_detached_architect_handoff_allows_independent_landing() {
    for (report, expected_calls) in [
        (
            json!({"outcome":"plan","steps":[{
                "change":HANDOFF_CHANGE,"example":HANDOFF_EXAMPLE,"check":HANDOFF_CHECK
            }]}),
            &[
                "developer",
                "architect",
                "guided developer",
                "independent developer",
            ][..],
        ),
        (
            json!({"outcome":"needs_input","reason":"Only the operator can identify the approved sample."}),
            &["developer", "architect", "independent developer"][..],
        ),
    ] {
        let calls = Arc::new(Mutex::default());
        let gateway = Gateway::start_with(FirstImplementation::NeedsInformation {
            report: report.to_string(),
            calls: Arc::clone(&calls),
        });
        let project = Project::new(&gateway.address.to_string());
        project.prepare_clean_checkout();
        project.write(
            "kvist.toml",
            &project
                .read("kvist.toml")
                .replace(
                    "detached_shelves = false",
                    "detached_shelves = true\nrequire_clean_checkout = true",
                )
                .replace("timeout_seconds = 5\n", "timeout_seconds = 30\n"),
        );
        project.commit(
            "Require a clean detached publishing checkout",
            &["kvist.toml", ".gitignore"],
        );
        project.checked(&["task", "approve-policy"]);
        assert_eq!(project.git(&["status", "--porcelain=v1"]), "");
        let baseline = project.head();

        let output = project.checked(&["task", "run", "src"]);
        assert_eq!(
            calls.lock().unwrap().as_slice(),
            expected_calls,
            "{report}:\n{output}"
        );
        assert!(
            project
                .journal(FIRST, "implement-code")
                .contains("\"deferred\":true"),
            "{output}"
        );
        let committed = project.git(&["show", &format!("HEAD:{QUEUE}")]);
        for (phase, _) in PHASES {
            project.assert_phase(FIRST, phase, "pending", &output);
            assert_queue_phase(&committed, FIRST, phase, "pending", &output);
            if phase != "implement-code" {
                assert!(
                    project.journal(FIRST, phase).is_empty(),
                    "{phase} ran:\n{output}"
                );
            }
            project.assert_phase(SECOND, phase, "completed", &output);
            assert_queue_phase(&committed, SECOND, phase, "completed", &output);
        }
        project.assert_unpublished_first(ORIGINAL);
        assert_eq!(project.git(&["rev-parse", "HEAD^"]), baseline);
        assert_eq!(
            project.git(&["show", &format!("HEAD:{PEER}")]),
            PEER_EDIT.trim_end()
        );
        assert_eq!(project.read(PEER), PEER_EDIT);
    }
}

#[test]
fn contract_detached_clean_checkout() {
    const OUTSIDE: &str = "operator.txt";
    const UNTRACKED: &str = "src/src/operator-note.txt";
    const STANDALONE: &str = "operator-follow-up-implement-code";

    let gateway = Gateway::start();
    let project = Project::new(&gateway.address.to_string());
    project.prepare_clean_checkout();

    let queue = project.read(QUEUE);
    let standalone = queue
        .split("\n  - id: ")
        .nth(1)
        .unwrap()
        .replacen("first-shelf-implement-code", STANDALONE, 1)
        .replacen("    item: first-shelf\n", "", 1);
    let queue = format!("{queue}\n  - id: {standalone}");
    project.write(QUEUE, &queue);
    project.commit("Prepare strict checkout fixture", &[QUEUE, ".gitignore"]);
    enable_shelves(&project);
    let config = project.read("kvist.toml").replace(
        "[task_run]\n",
        "[task_run]\nrequire_clean_checkout = true\n",
    );
    project.write("kvist.toml", &config);
    project.commit("Require a clean publishing checkout", &["kvist.toml"]);

    let checkout = || {
        (
            project.head(),
            project.git(&["ls-files", "--stage"]),
            project.git(&["diff", "--binary", "HEAD", "--"]),
            project.git(&["status", "--porcelain=v1", "--untracked-files=all"]),
            project.read(QUEUE),
            fs::read(project.root.join(UNTRACKED)).ok(),
        )
    };
    let assert_held = |args: &[&str], expected: &[&str]| {
        let before = checkout();
        let diagnostic = output_text(&project.run(args));
        let lower = diagnostic.to_lowercase();
        assert!(
            expected.iter().all(|term| lower.contains(*term)),
            "kvist {args:?} did not report {expected:?}:\n{diagnostic}"
        );
        assert_eq!(checkout(), before, "kvist {args:?} changed the checkout");
        assert_eq!(gateway.turns(), 0, "kvist {args:?} called the model");
    };
    let selected = ["task", "run", "src", FIRST];
    assert_held(&selected, &["approv"]);
    project.checked(&["task", "approve-policy"]);
    assert_eq!(
        project.git(&["status", "--porcelain=v1", "--untracked-files=all"]),
        ""
    );
    assert_held(
        &["task", "run", "src", STANDALONE],
        &["standalone", "checkout"],
    );

    project.write(OUTSIDE, "unpublished operator edit outside the component\n");
    project.git(&["add", "--", OUTSIDE]);
    let before = checkout();
    let status = project.checked(&["status"]);
    let status_json: serde_json::Value = serde_json::from_str(&status).unwrap();
    let components = status_json["summary"]["components"]
        .as_array()
        .expect("status summary components");
    let holds_checkout = components.iter().any(|component| {
        component["checkpoint"].is_object()
            && component["checkpoint"]
                .to_string()
                .to_lowercase()
                .contains("checkout")
    });
    assert!(
        holds_checkout,
        "status did not show the publishing checkout hold:\n{status}"
    );
    assert_eq!(checkout(), before);
    assert_held(&["task", "run"], &["checkout", OUTSIDE]);
    project.git(&["restore", "--staged", "--", OUTSIDE]);
    assert_held(&selected, &["checkout", OUTSIDE]);
    project.git(&["restore", "--", OUTSIDE]);

    project.write(UNTRACKED, "unpublished untracked note\n");
    assert_held(&["task", "run"], &["checkout", UNTRACKED]);
    fs::remove_file(project.root.join(UNTRACKED)).unwrap();

    let queue_only = format!("{queue}\n# An unstaged queue comment.\n");
    project.write(QUEUE, &queue_only);
    project.git(&["add", "--", QUEUE]);
    assert_held(&selected, &["checkout", "src/todos.yaml"]);
    project.git(&["restore", "--staged", "--", QUEUE]);

    let changed = queue_only.replacen(
        "Exercise the detached task checkpoint contract.",
        "Change a task definition without committing it.",
        1,
    );
    project.write(QUEUE, &changed);
    assert_held(&["task", "run"], &["task definitions"]);
    project.write(QUEUE, &queue_only);

    let dispatched = project.checked(&selected);
    assert!(
        gateway.turns() > 0,
        "queue-only edit held dispatch:\n{dispatched}"
    );
    project.assert_phase(FIRST, "implement-code", "completed", &dispatched);
}

#[test]
fn contract_detached_task_shelves() {
    for overlap in [false, true] {
        let gateway = Gateway::start();
        let project = Project::new(&gateway.address.to_string());
        project.checked(&["task", "approve-policy"]);
        let config = project.read("kvist.toml");
        project.write(
            "kvist.toml",
            &config.replace("detached_shelves = false", "detached_shelves = true"),
        );
        project.commit("Opt in to detached shelves", &["kvist.toml"]);
        fs::set_permissions(project.root.join(QUEUE), fs::Permissions::from_mode(0o640)).unwrap();
        let baseline = project.head();
        let preserved = project.operator_state();
        let before = project.snapshot();
        let denied = project.run(&["task", "run", "src", FIRST]);
        let diagnostic = output_text(&denied);
        let doctor = || output_text(&project.run(&["doctor"]));
        assert!(
            !denied.status.success() && diagnostic.to_lowercase().contains("approv"),
            "turning on detached shelves must invalidate the old policy approval:\n{diagnostic}\n{}",
            doctor()
        );
        assert_eq!(
            project.snapshot(),
            before,
            "stale policy changed project state"
        );
        assert!(!project.root.join("src/.kvist-attempts").exists());
        assert_eq!(gateway.turns(), 0, "stale policy performed model inference");
        assert_eq!(project.checks(), "");
        project.checked(&["task", "approve-policy"]);

        let requirements = project.git(&["rev-parse", "HEAD:src/REQUIREMENTS.md"]);
        let output = project.run(&["task", "run", "src", FIRST]);
        let paused = output_text(&output);
        assert!(
            output.status.success(),
            "approved shelf run against {baseline} failed; committed src/REQUIREMENTS.md \
             is blob {requirements}:\n{paused}"
        );
        project.assert_phase(FIRST, "implement-code", "completed", &paused);
        project.assert_phase(FIRST, "security-audit", "blocked", &paused);
        project.assert_phase(SECOND, "implement-code", "pending", &paused);
        assert_eq!(
            project.head(),
            baseline,
            "parking is not publication:\n{paused}"
        );
        project.assert_unpublished_first(ORIGINAL);
        assert!(
            project
                .checks()
                .lines()
                .any(|line| line == "first isolated"),
            "{paused}"
        );
        let journal = project.journal(FIRST, "implement-code");
        assert!(
            !journal.is_empty(),
            "the original checkout owns the attempt evidence"
        );
        let review_name = format!("src/.kvist/continuous-reviews/{FIRST}-source-review");
        let review_path = format!("{review_name}.json");
        let original_review = project.read(&review_path);
        let review_journal = project.journal(FIRST, "source-review");
        project.assert_retained_edits();
        let parked = project.run(&["status", "src"]);
        assert_eq!(project.operator_state(), preserved);

        let continued = project.checked(&["task", "run"]);
        for (phase, _) in PHASES {
            project.assert_phase(SECOND, phase, "completed", &continued);
        }
        project.assert_proposed_impl(SECOND);
        project.assert_phase(FIRST, "security-audit", "blocked", &continued);
        assert_eq!(project.git(&["rev-parse", "HEAD^"]), baseline);
        assert_eq!(
            project.git(&["log", "-1", "--format=%s"]),
            format!("src: record changes for {SECOND}")
        );
        assert_eq!(
            project.git(&["show", &format!("HEAD:{PEER}")]),
            PEER_EDIT.trim_end()
        );
        assert_eq!(project.read(PEER), PEER_EDIT);
        assert!(
            project
                .checks()
                .lines()
                .any(|line| line == "second isolated"),
            "{continued}"
        );
        project.assert_unpublished_first(ORIGINAL);
        project.assert_retained_edits();
        assert_eq!(project.journal(FIRST, "implement-code"), journal);
        assert_eq!(project.operator_state(), preserved);

        gateway.unblock.store(true, Ordering::SeqCst);
        project.checked(&["task", "transition", "src", FIRST, "pending"]);
        if overlap {
            assert_automatic_discard(&project, &gateway, &journal);
        } else {
            let peer_tip = project.head();
            let previous_checks = project.checks();
            let resumed = project.checked(&["task", "run", "src", FIRST]);
            for (phase, _) in PHASES {
                project.assert_phase(FIRST, phase, "completed", &resumed);
            }
            let original: Value = serde_json::from_str(&original_review).unwrap();
            let attempt = original["attempt_id"].as_str().unwrap();
            let refreshed: Value = serde_json::from_str(
                &project.read(&format!("{review_name}.{attempt}.replay-{peer_tip}.json")),
            )
            .unwrap();
            assert_ne!(refreshed["source_digest"], original["source_digest"]);
            assert_eq!(refreshed["replay_target"], peer_tip);
            assert_eq!(refreshed["attempt_id"], attempt);
            assert_eq!(
                project.read(&format!("{review_name}.{attempt}.json")),
                original_review
            );
            assert_eq!(project.read(&review_path), original_review);
            let refreshed_journal = project.journal(FIRST, "source-review");
            assert_eq!(refreshed_journal, review_journal);
            assert!(
                project
                    .checks()
                    .strip_prefix(&previous_checks)
                    .unwrap()
                    .lines()
                    .any(|line| line == "first reverified on peer baseline"),
                "resumption must verify the saved edits on the advanced target:\n{resumed}"
            );
            assert_eq!(project.git(&["rev-parse", "HEAD^"]), peer_tip);
            for (path, expected) in [
                (TRACKED, TRACKED_EDIT),
                (ADDED, ADDED_EDIT),
                (PEER, PEER_EDIT),
            ] {
                assert_eq!(
                    project.git(&["show", &format!("HEAD:{path}")]),
                    expected.trim_end()
                );
                assert_eq!(project.read(path), expected);
            }
            let evidence = project.journal(FIRST, "implement-code");
            assert!(
                evidence.starts_with(&journal),
                "lost original attempt history"
            );
            assert!(
                !evidence.lines().any(|line| {
                    let event: Value = serde_json::from_str(line).unwrap();
                    matches!(event["disposition"].as_str(), Some("accept" | "accepted"))
                }),
                "publication must not record human acceptance"
            );
        }
        assert_eq!(project.operator_state(), preserved);
        assert_eq!(
            fs::metadata(project.root.join(QUEUE))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            0o640
        );
        assert_no_shelf_status(&parked);
    }
}

#[test]
fn contract_detached_task_shelves_parks_failed_assertions_and_continues() {
    let gateway = Gateway::start();
    let project = Project::new(&gateway.address.to_string());
    let operator = project.operator_state();
    let baseline = request_retry_of_failed_assertions(&project);
    let pending_journal = project.journal(FIRST, "contract-tests");
    let before_retry = project.snapshot();
    let turns = gateway.turns();
    let checks = project.checks();

    let retry = output_text(&project.run(&["task", "run", "src", FIRST]));
    let diagnostic = retry.to_ascii_lowercase();
    assert!(
        diagnostic.contains("separate") && diagnostic.contains("implementation"),
        "retrying a confirmed assertion failure must request separate implementation:\n{retry}"
    );
    assert_no_shelf_status(&project.run(&["status", "src"]));
    assert_eq!(
        project.snapshot(),
        before_retry,
        "retry changed the publishing checkout or attempt evidence"
    );
    assert_eq!(project.operator_state(), operator);
    assert_eq!(gateway.turns(), turns, "retry performed model inference");
    assert_eq!(project.checks(), checks, "retry ran verification");

    let peer = project.checked(&["task", "run", "src", SECOND]);
    for (phase, _) in PHASES {
        project.assert_phase(SECOND, phase, "completed", &peer);
    }
    project.assert_phase(FIRST, "contract-tests", "pending", &peer);
    assert_eq!(project.journal(FIRST, "contract-tests"), pending_journal);
    assert_no_shelf_status(&project.run(&["status", "src"]));
    project.assert_unpublished_first(ORIGINAL);
    project.assert_retained_edits();
    assert_eq!(project.operator_state(), operator);
    assert_eq!(project.git(&["rev-parse", "HEAD^"]), baseline);
    assert_eq!(
        project.git(&["show", &format!("HEAD:{PEER}")]),
        PEER_EDIT.trim_end()
    );
}

#[test]
fn contract_detached_task_shelves_retries_assertions_after_committed_correction() {
    const CORRECTIVE: &str = "corrective-shelf";
    const CASE: &str = "tests/src/first_shelf_public_case.rs";
    const HELD_CASE: &str = "#[test]\nfn first_shelf_public_case() {}\n";
    const CORRECTED_CASE: &str = "// Corrected fixture for the same named assertion.\n#[test]\nfn first_shelf_public_case() {}\n";
    for suite_changed in [false, true] {
        let gateway = Gateway::start();
        let project = Project::new(&gateway.address.to_string());
        let operator = project.operator_state();
        let baseline = request_retry_of_failed_assertions(&project);
        let pending_journal = project.journal(FIRST, "contract-tests");

        let corrective = format!(
            r#"
  - id: {CORRECTIVE}-implement-code
    item: {CORRECTIVE}
    title: Correct the held requirement
    description: Deliver an independent source fix for the failed assertion.
    context: The original assertion remains authoritative.
    purpose: Correct the behavior without editing the assertion.
    expected_outcome: The retained assertion passes on the corrected source.
    kind: implementation
    status: completed
    depends_on: []
    requirements: [REQUIREMENTS.md#Purpose-and-scope]
    timestamps:
      created_at: 2026-11-29T12:01:00Z
      updated_at: 2026-11-29T12:01:00Z
      completed_at: 2026-11-29T12:01:00Z
    blocked_reason: null
"#
        );
        let append = |queue: &str| format!("{}{corrective}", queue.trim_end());
        // Publish the corrective entry without publishing the held item's live dispositions.
        let live_queue = append(&project.read(QUEUE));
        let committed_queue = project.git(&["show", &format!("{baseline}:{QUEUE}")]);
        project.write(QUEUE, &append(&committed_queue));
        project.write(PEER, PEER_EDIT);
        project.git(&["add", "--", PEER]);
        let mut paths = vec![QUEUE, PEER];
        if suite_changed {
            project.write(CASE, CORRECTED_CASE);
            paths.push(CASE);
        }
        project.commit("Publish independent corrective work", &paths);
        project.write(QUEUE, &live_queue);
        let corrective_tip = project.head();
        fs::remove_file(project.scratch.path().join("fail-first-contract")).unwrap();
        gateway.unblock.store(true, Ordering::SeqCst);
        let checks = project.checks();

        let authoring = gateway.authoring_turns.load(Ordering::SeqCst);
        let resumed = project.checked(&["task", "run", "src", FIRST]);
        assert_eq!(
            gateway.authoring_turns.load(Ordering::SeqCst),
            authoring,
            "retry must not rerun authoring:\n{resumed}"
        );
        assert!(
            project
                .checks()
                .strip_prefix(&checks)
                .unwrap()
                .lines()
                .any(|line| line == "passed first_shelf_public_case on peer baseline"),
            "retry must freshly verify the named assertion on the corrective source:\n{resumed}"
        );
        let journal = project.journal(FIRST, "contract-tests");
        assert!(journal.starts_with(&pending_journal));
        assert_eq!(
            journal.lines().any(|line| {
                let event: Value = serde_json::from_str(line).unwrap();
                event["phase"] == "contract-fixture-retry"
                    && event["consent"] == "selected-task-run"
            }),
            suite_changed,
            "only the committed fixture correction should record selected-run consent"
        );
        for (phase, _) in PHASES {
            project.assert_phase(FIRST, phase, "completed", &resumed);
            assert!(
                !project.journal(FIRST, phase).lines().any(|line| {
                    let event: Value = serde_json::from_str(line).unwrap();
                    matches!(event["disposition"].as_str(), Some("accept" | "accepted"))
                }),
                "publication must not record human acceptance"
            );
        }
        project.assert_phase(CORRECTIVE, "implement-code", "completed", &resumed);
        project.assert_phase(SECOND, "implement-code", "pending", &resumed);
        assert_eq!(project.git(&["rev-parse", "HEAD^"]), corrective_tip);
        let expected_case = if suite_changed {
            CORRECTED_CASE
        } else {
            HELD_CASE
        };
        for (path, expected) in [
            (TRACKED, TRACKED_EDIT),
            (ADDED, ADDED_EDIT),
            (PEER, PEER_EDIT),
            (CASE, expected_case),
        ] {
            assert_eq!(
                project.git(&["show", &format!("HEAD:{path}")]),
                expected.trim_end()
            );
            assert_eq!(project.read(path), expected);
        }
        assert_eq!(project.operator_state(), operator);
    }
}

#[test]
fn contract_detached_task_shelves_stops_on_unclassified_verification_failure() {
    let gateway = Gateway::start();
    let project = Project::new(&gateway.address.to_string());
    enable_shelves(&project);
    fs::write(project.scratch.path().join("abort-first-contract"), "").unwrap();
    let baseline = project.head();

    let output = project.run(&["task", "run"]);
    let stopped = output_text(&output);
    assert!(
        !output.status.success() && stopped.contains("Project run stopped in `.`"),
        "{stopped}"
    );
    project.assert_phase(SECOND, "implement-code", "pending", &stopped);
    assert_no_shelf_status(&project.run(&["status", "src"]));
    assert_eq!(project.head(), baseline);
    project.assert_unpublished_first(ORIGINAL);

    // The actual failed run can stop dispatch, but no manual cleanup is
    // needed for the next run to schedule an independent task.
    let continued = project.checked(&["task", "run", "src", SECOND]);
    project.assert_phase(SECOND, "compliance-review", "completed", &continued);
    assert_eq!(project.read(PEER), PEER_EDIT);
}

#[test]
fn contract_detached_discards_incompatible_work_after_policy_reapproval() {
    let gateway = Gateway::start();
    let project = Project::new(&gateway.address.to_string());
    enable_shelves(&project);

    let paused = project.checked(&["task", "run", "src", FIRST]);
    project.assert_phase(FIRST, "implement-code", "completed", &paused);
    project.assert_phase(FIRST, "security-audit", "blocked", &paused);
    project.assert_unpublished_first(ORIGINAL);
    gateway.unblock.store(true, Ordering::SeqCst);
    project.checked(&["task", "transition", "src", FIRST, "pending"]);

    // Change the approval-bound runner digest without changing the Git target.
    rotate_runner_digest(&project);
    let held = project.snapshot();
    let denied = project.run(&["task", "run", "src", FIRST]);
    let diagnostic = output_text(&denied);
    assert!(
        !denied.status.success() && diagnostic.to_lowercase().contains("approv"),
        "{diagnostic}"
    );
    assert_eq!(project.snapshot(), held);
    project.checked(&["task", "approve-policy"]);

    let before = project.snapshot();
    let operator = project.operator_state();
    let checks = project.checks();
    let authoring = gateway.authoring_turns.load(Ordering::SeqCst);
    let journal = project.journal(FIRST, "implement-code");

    let resumed = project.checked(&["task", "run", "src", FIRST]);
    for (phase, _) in PHASES {
        project.assert_phase(FIRST, phase, "completed", &resumed);
    }
    assert!(
        gateway.authoring_turns.load(Ordering::SeqCst) > authoring,
        "{resumed}"
    );
    assert!(
        project
            .journal(FIRST, "implement-code")
            .starts_with(&journal)
    );
    assert!(
        project
            .checks()
            .strip_prefix(&checks)
            .unwrap()
            .lines()
            .any(|line| line == "first isolated"),
        "the next run must freshly verify its edits:\n{resumed}"
    );
    assert_eq!(project.git(&["rev-parse", "HEAD^"]), before.head);
    for (path, expected) in [(TRACKED, TRACKED_EDIT), (ADDED, ADDED_EDIT)] {
        assert_eq!(
            project.git(&["show", &format!("HEAD:{path}")]),
            expected.trim_end()
        );
    }
    assert_eq!(project.operator_state(), operator);
}

#[test]
fn contract_detached_work_does_not_override_manual_commit_policy() {
    let gateway = Gateway::start();
    let project = Project::new(&gateway.address.to_string());
    project.prepare_clean_checkout();
    enable_shelves(&project);
    let paused = project.checked(&["task", "run", "src", FIRST]);
    project.assert_phase(FIRST, "security-audit", "blocked", &paused);
    project.assert_unpublished_first(ORIGINAL);
    let journal = project.journal(FIRST, "implement-code");
    gateway.unblock.store(true, Ordering::SeqCst);
    project.checked(&["task", "transition", "src", FIRST, "pending"]);

    let config = project
        .read("kvist.toml")
        .replace("commit = \"item\"", "commit = \"manual\"");
    project.write("kvist.toml", &config);
    project.checked(&["task", "approve-policy"]);
    let head = project.head();

    let completed = project.checked(&["task", "run", "src", FIRST]);
    project.assert_phase(FIRST, "compliance-review", "completed", &completed);
    assert!(
        project
            .journal(FIRST, "implement-code")
            .starts_with(&journal)
    );
    assert_eq!(project.read(TRACKED), TRACKED_EDIT);
    assert_eq!(
        project.head(),
        head,
        "manual policy must not commit:\n{completed}"
    );
}

#[test]
fn contract_detached_checkpoint_commits_accepted_metadata_without_live_phase_state() {
    const REQUIREMENTS: &str = "src/REQUIREMENTS.md";
    let gateway = Gateway::start();
    let project = Project::new(&gateway.address.to_string());
    enable_shelves(&project);

    let paused = project.checked(&["task", "run", "src", FIRST]);
    project.assert_phase(FIRST, "implement-code", "completed", &paused);
    project.assert_phase(FIRST, "security-audit", "blocked", &paused);
    let parked = project.read(QUEUE);
    let operator = project.operator_state();

    let requirements = project.read(REQUIREMENTS);
    project.write(
        REQUIREMENTS,
        &format!("{requirements}\n\nKeep unrelated work out of detached checkpoints.\n"),
    );
    project.commit("Commit revised requirements", &[REQUIREMENTS]);
    let controlled_tip = project.head();

    let accepted = project.checked(&["component", "accept", "src"]);
    let accepted_queue = project.read(QUEUE);
    let metadata = |queue: &str| queue.split_once("\ntasks:").unwrap().0.to_owned();
    assert_ne!(metadata(&accepted_queue), metadata(&parked), "{accepted}");
    assert_eq!(project.head(), controlled_tip);
    project.assert_phase(FIRST, "implement-code", "completed", &accepted);
    project.assert_phase(FIRST, "security-audit", "blocked", &accepted);

    let published = project.checked(&["task", "run", "src", SECOND]);
    project.assert_phase(SECOND, "compliance-review", "completed", &published);
    let checkpoint = project.git(&["rev-parse", "HEAD^"]);
    assert_eq!(
        project.git(&["show", "-s", "--format=%s", &checkpoint]),
        "Update task queue revisions for src"
    );
    assert_eq!(
        project.git(&["rev-parse", &format!("{checkpoint}^")]),
        controlled_tip,
        "acceptance metadata must checkpoint separately from task publication:\n{published}"
    );
    assert_eq!(
        project.git(&[
            "diff-tree",
            "--no-commit-id",
            "--name-only",
            "-r",
            &checkpoint
        ]),
        QUEUE,
        "the metadata checkpoint included staged or private work"
    );
    let checkpoint_queue = project.git(&["show", &format!("{checkpoint}:{QUEUE}")]);
    assert_eq!(metadata(&checkpoint_queue), metadata(&accepted_queue));
    for item in [FIRST, SECOND] {
        for (phase, _) in PHASES {
            assert_queue_phase(&checkpoint_queue, item, phase, "pending", &published);
        }
    }
    project.assert_phase(FIRST, "implement-code", "completed", &published);
    project.assert_phase(FIRST, "security-audit", "blocked", &published);
    project.assert_unpublished_first(ORIGINAL);
    assert_eq!(project.operator_state(), operator);

    assert_no_shelf_status(&project.run(&["status", "src"]));
}

fn enable_shelves(project: &Project) {
    project.write(
        "kvist.toml",
        &project
            .read("kvist.toml")
            .replace("detached_shelves = false", "detached_shelves = true"),
    );
    project.commit("Opt in to detached shelves", &["kvist.toml"]);
    project.checked(&["task", "approve-policy"]);
}

fn rotate_runner_digest(project: &Project) {
    let runner = project.scratch.path().join("shelf-runner");
    let script = fs::read_to_string(&runner).unwrap();
    fs::write(&runner, format!("{script}\n# Rotate the runner digest.\n")).unwrap();
}

fn request_retry_of_failed_assertions(project: &Project) -> String {
    enable_shelves(project);
    fs::write(project.scratch.path().join("fail-first-contract"), "").unwrap();
    let baseline = project.head();

    let paused = project.checked(&["task", "run", "src", FIRST]);
    project.assert_phase(FIRST, "contract-tests", "blocked", &paused);
    assert!(
        paused.contains("Authoring finished; public contract tests failed. Failing test: first_shelf_public_case. fixture assertion failed")
            && paused.contains("Task `first-shelf` in `.` (public contract tests): blocked. No later phase of the selected task will run."),
        "{paused}"
    );
    assert_no_shelf_status(&project.run(&["status", "src"]));
    let hold = project.journal(FIRST, "contract-tests");
    assert!(hold.contains("contract-assertion-failed"), "{paused}");
    assert_eq!(project.head(), baseline);

    let pending = project.checked(&["task", "transition", "src", FIRST, "pending"]);
    project.assert_phase(FIRST, "contract-tests", "pending", &pending);
    assert!(
        project.journal(FIRST, "contract-tests").starts_with(&hold),
        "requesting pending must preserve the failed attempt evidence:\n{pending}"
    );
    baseline
}

fn assert_automatic_discard(project: &Project, gateway: &Gateway, journal: &str) {
    const OPERATOR: &str = "operator committed an overlapping edit\n";
    project.write(TRACKED, OPERATOR);
    project.commit("Operator overlap", &[TRACKED]);
    project.assert_unpublished_first(OPERATOR);
    assert_no_shelf_status(&project.run(&["status", "src"]));
    let overlap = project.head();
    let authoring = gateway.authoring_turns.load(Ordering::SeqCst);
    let rerun = project.checked(&["task", "run", "src", FIRST]);
    for (phase, _) in PHASES {
        project.assert_phase(FIRST, phase, "completed", &rerun);
        project.assert_phase(SECOND, phase, "completed", &rerun);
    }
    assert!(
        gateway.authoring_turns.load(Ordering::SeqCst) > authoring,
        "{rerun}"
    );
    assert!(
        project
            .journal(FIRST, "implement-code")
            .starts_with(journal)
    );
    assert_eq!(project.git(&["rev-parse", "HEAD^"]), overlap);
    assert_eq!(
        project.git(&["show", &format!("{overlap}:{TRACKED}")]),
        OPERATOR.trim_end()
    );
    assert_eq!(
        project.git(&["show", &format!("HEAD:{TRACKED}")]),
        TRACKED_EDIT.trim_end()
    );
}

fn assert_no_shelf_status(output: &Output) {
    let status = output_text(output);
    assert!(
        output.status.success()
            && !status.contains("Detached task shelves")
            && !status.contains("recover --all")
            && !status.contains("needs reconciliation")
            && !status.contains("Auto-commit:")
            && !status.contains("\"kind\":\"detached\""),
        "status exposed execution cache internals:\n{status}"
    );
    for content in [TRACKED_EDIT, ADDED_EDIT] {
        assert!(
            !status.contains(content.trim()),
            "status disclosed saved source"
        );
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Snapshot {
    head: String,
    index: String,
    queue: String,
    tracked: String,
    added: Option<String>,
    evidence: Vec<String>,
}

struct Project {
    scratch: tempfile::TempDir,
    root: PathBuf,
}

impl Project {
    fn new(address: &str) -> Self {
        let scratch = tempfile::Builder::new()
            .prefix("kvist-shelf-contract-")
            .tempdir()
            .unwrap();
        let root = scratch.path().join("checkout");
        fs::create_dir(&root).unwrap();
        let project = Self { scratch, root };
        project.provision_rust_resources();
        project.git(&["init", "--quiet", "--initial-branch=main", "--template="]);
        for (key, value) in [
            ("user.name", "Shelf Fixture"),
            ("user.email", "shelf@example.invalid"),
            ("commit.gpgsign", "false"),
        ] {
            project.git(&["config", key, value]);
        }
        project.checked(&["init"]);
        let backend = Path::new("/usr/bin/true").canonicalize().unwrap();
        let runner = project.scratch.path().join("shelf-runner");
        fs::write(
            &runner,
            RUNNER
                .replace("@BACKEND@", backend.to_str().unwrap())
                .replace("@KVIST@", env!("CARGO_BIN_EXE_kvist"))
                .replace("@SCRATCH@", project.scratch.path().to_str().unwrap()),
        )
        .unwrap();
        fs::set_permissions(&runner, fs::Permissions::from_mode(0o755)).unwrap();
        project.write(
            "kvist.toml",
            &format!(
                r#"schema_version = 1
component_root = "src"
[vcs]
kind = "git"
[agent.registry]
path = "providers.toml"
[agent.roles.developer]
profile = "fixture"
[agent.roles.architect]
profile = "fixture"
[agent.roles.security_reviewer]
profile = "fixture"
[task_run]
commit = "item"
detached_shelves = false
[test_policy]
schema_version = 1
working_directory = "component"
environment_allowlist = []
timeout_seconds = 5
max_output_bytes = 4096
[[test_policy.commands]]
component = "."
command = "/usr/bin/echo fixture-shelf-check"
[sandbox]
schema_version = 1
runner = '{}'
backend = '{}'
mount = "component"
environment_allowlist = []
network = "deny"
"#,
                runner.display(),
                backend.display()
            ),
        );
        project.write(
            "providers.toml",
            &format!(
                r#"schema_version = 1
[profiles.fixture.backend]
kind = "native"
provider = "llama-server"
base_url = "http://{address}"
model = "shelf-fixture-model"
context_limit = 131072
"#
            ),
        );
        let ignore = fs::read_to_string(project.root.join(".gitignore")).unwrap_or_default();
        project.write(".gitignore", &format!("{ignore}\n/.kvist/task-shelves/\n"));
        let mut queue = project
            .read("src/TODOS.yaml")
            .replace("tasks: []", "tasks:\n");
        for item in [FIRST, SECOND] {
            let mut dependency = String::new();
            for (phase, kind) in PHASES {
                let id = format!("{item}-{phase}");
                queue.push_str(&format!(
                    r#"  - id: {id}
    item: {item}
    title: Verify the {id} fixture
    description: Exercise the detached task checkpoint contract.
    context: This is a disposable public CLI fixture.
    purpose: Check that the selected tasks have isolated source.
    expected_outcome: Unfinished changes do not enter another item's checkpoint.
    kind: {kind}
    status: pending
    depends_on: [{dependency}]
    requirements: [REQUIREMENTS.md#Purpose-and-scope]
    timestamps:
      created_at: 2026-11-29T12:00:00Z
      updated_at: 2026-11-29T12:00:00Z
      completed_at: null
    blocked_reason: null
"#
                ));
                if phase == "contract-tests" {
                    queue.push_str(&format!("    regression_tests: [{}]\n", test_name(item)));
                }
                dependency = id;
            }
        }
        project.write("src/TODOS.yaml", &queue);
        fs::create_dir_all(project.root.join("src/src")).unwrap();
        fs::create_dir_all(project.root.join("tests/src")).unwrap();
        project.write(
            "Cargo.toml",
            "[workspace]\nmembers = [\"src\"]\nresolver = \"3\"\n",
        );
        project.write(
            "Cargo.lock",
            "version = 4\n\n[[package]]\nname = \"shelf-fixture\"\nversion = \"0.1.0\"\n",
        );
        project.write(
            "src/Cargo.toml",
            "[package]\nname = \"shelf-fixture\"\nversion = \"0.1.0\"\nedition = \"2024\"\n\
             \n[[test]]\nname = \"kvist-contract\"\npath = \"../tests/src/contract.rs\"\n",
        );
        project.write("src/src/lib.rs", "");
        project.write(
            "tests/src/contract.rs",
            "include!(\"first_shelf_public_case.rs\");\ninclude!(\"second_shelf_public_case.rs\");\n",
        );
        for item in [FIRST, SECOND] {
            project.write(&format!("tests/src/{}.rs", test_name(item)), "");
        }
        project.write(TRACKED, ORIGINAL);
        project.write("operator.txt", "operator committed baseline\n");
        project.git(&["add", "."]);
        project.git(&["commit", "--quiet", "-m", "Fixture baseline"]);
        project.git(&["branch", "operator-anchor"]);

        project.write("operator.txt", "operator stash entry\n");
        project.git(&["stash", "push", "--quiet", "-m", "Fixture stash"]);
        project.write("operator.txt", "operator staged version\n");
        project.git(&["add", "--", "operator.txt"]);
        project.write("operator.txt", "operator unstaged version\n");
        project.write("src/src/operator-note.txt", "operator untracked note\n");
        project.write(
            IMPL,
            &format!(
                "{}\n<!-- Operator's unpublished note. -->\n",
                project.read(IMPL)
            ),
        );
        project
    }

    fn prepare_clean_checkout(&self) {
        self.git(&[
            "restore",
            "--source=HEAD",
            "--staged",
            "--worktree",
            "--",
            "operator.txt",
            IMPL,
        ]);
        fs::remove_file(self.root.join("src/src/operator-note.txt")).unwrap();
        let ignore = self.read(".gitignore");
        self.write(
            ".gitignore",
            &format!("{ignore}\n/src/.kvist/\n/src/.kvist-attempts/\n"),
        );
    }

    fn provision_rust_resources(&self) {
        // Authoring checks the system Rustup inventory, but the fake runner
        // never invokes Cargo. Supply an installed layout without host state.
        //
        // kvist's `task run` resolves the toolchain by invoking `rustup`
        // (`rustup which cargo --toolchain <channel>`, `rustup default`,
        // `rustup toolchain list`, `rustup component list/add`). A fixture
        // without a `rustup` executable and a wired `RUSTUP_HOME` fails with
        // "cannot invoke rustup: No such file or directory (os error 2)",
        // blocking every detached shelf case before inference. So the fixture
        // supplies a `rustup` executable at the Rustup home's bin and a
        // self-contained script that answers the forms kvist invokes, mirroring
        // the working protected-authoring fixture.
        let toolchain = "1.95.0-x86_64-unknown-linux-gnu";
        let rustup = self.scratch.path().join(".rustup");
        let installation = rustup.join("toolchains").join(toolchain);
        super::install_fixture_rust_tools(&installation);
        fs::write(
            rustup.join("settings.toml"),
            format!("version = \"12\"\ndefault_toolchain = \"{toolchain}\"\n"),
        )
        .unwrap();
        fs::write(
            installation.join("lib/rustlib/multirust-channel-manifest.toml"),
            "manifest-version = \"2\"\n",
        )
        .unwrap();
        fs::create_dir(self.scratch.path().join(".cargo")).unwrap();
        // A `rustup` executable at the Rustup home's bin, answering the forms
        // kvist invokes: `default` (the pinned/default channel),
        // `which <tool> --toolchain <channel>` (the toolchain bin path),
        // `toolchain list` (installed channels), and `component
        // list/add`/`toolchain install` (no-op success, already installed).
        let rustup_bin = rustup.join("bin");
        fs::create_dir_all(&rustup_bin).unwrap();
        let rustup_path = rustup_bin.join("rustup");
        fs::write(
            &rustup_path,
            r##"#!/bin/sh
# Fixture rustup: answers the toolchain-resolution forms kvist invokes,
# without host state or network. The default channel is the fixture
# toolchain; `which <tool> --toolchain <channel>` returns the toolchain
# bin path; `toolchain list` lists installed channels; component add and
# toolchain install are no-op success (the fixture is already installed).
case "$*" in
    'default')
        printf '%s\n' '1.95.0-x86_64-unknown-linux-gnu' ;;
    'which cargo --toolchain 1.95.0-x86_64-unknown-linux-gnu'|'which rustc --toolchain 1.95.0-x86_64-unknown-linux-gnu')
        printf '%s\n' "${RUSTUP_HOME:-$HOME/.rustup}/toolchains/1.95.0-x86_64-unknown-linux-gnu/bin/$2" ;;
    'which --toolchain 1.95.0-x86_64-unknown-linux-gnu cargo'|'which --toolchain 1.95.0-x86_64-unknown-linux-gnu rustc')
        printf '%s\n' "${RUSTUP_HOME:-$HOME/.rustup}/toolchains/1.95.0-x86_64-unknown-linux-gnu/bin/$4" ;;
    'which cargo'|'which rustc')
        printf '%s\n' "${RUSTUP_HOME:-$HOME/.rustup}/toolchains/1.95.0-x86_64-unknown-linux-gnu/bin/$2" ;;
    'toolchain list')
        printf '%s\n' '1.95.0-x86_64-unknown-linux-gnu (default)' ;;
    'component list --installed --toolchain 1.95.0-x86_64-unknown-linux-gnu'|'component list --toolchain 1.95.0-x86_64-unknown-linux-gnu --installed')
        printf '%s\n' 'clippy-x86_64-unknown-linux-gnu' 'rustfmt-x86_64-unknown-linux-gnu' ;;
    'component add rustfmt clippy --toolchain 1.95.0-x86_64-unknown-linux-gnu'|'component add rustfmt clippy --toolchain 1.95.0')
        exit 0 ;;
    'toolchain install '*)
        exit 0 ;;
    *)
        printf 'unexpected fixture rustup arguments: %s\n' "$*" >&2
        exit 1 ;;
esac
"##,
        )
        .unwrap();
        fs::set_permissions(&rustup_path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn command(&self, executable: &str) -> Command {
        let mut command = Command::new(executable);
        // The fixture Rustup home and its bin are wired so kvist's toolchain
        // resolution finds the fixture `rustup` and reads the fixture
        // toolchain layout, without host state. The fixture bin is prepended
        // to the ambient PATH so `rustup` resolves; RUSTUP_HOME points at the
        // fixture Rustup home so `rustup` reads the fixture settings and
        // toolchain. This mirrors the working protected-authoring fixture and
        // unblocks the detached shelf cases that previously failed with
        // "cannot invoke rustup: No such file or directory (os error 2)".
        let rustup_home = self.scratch.path().join(".rustup");
        let rustup_bin = rustup_home.join("bin");
        let path = std::env::join_paths(std::iter::once(rustup_bin).chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        )))
        .unwrap();
        command
            .current_dir(&self.root)
            .env_clear()
            .env("PATH", &path)
            .env("HOME", self.scratch.path())
            .env("XDG_CONFIG_HOME", self.scratch.path().join("config"))
            .env("XDG_STATE_HOME", self.scratch.path().join("state"))
            .env("TMPDIR", self.scratch.path())
            .env("RUSTUP_HOME", &rustup_home)
            .env("RUSTUP_AUTO_INSTALL", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null");
        command
    }

    fn run(&self, args: &[&str]) -> Output {
        self.command(env!("CARGO_BIN_EXE_kvist"))
            .args(args)
            .output()
            .unwrap()
    }

    fn checked(&self, args: &[&str]) -> String {
        let output = self.run(args);
        let diagnostic = output_text(&output);
        assert!(output.status.success(), "kvist {args:?}:\n{diagnostic}");
        diagnostic
    }

    fn git(&self, args: &[&str]) -> String {
        let output = self.command("git").args(args).output().unwrap();
        assert!(
            output.status.success(),
            "git {args:?}:\n{}",
            output_text(&output)
        );
        String::from_utf8(output.stdout)
            .unwrap()
            .trim_end()
            .to_owned()
    }

    fn commit(&self, message: &str, paths: &[&str]) {
        self.git(&[&["commit", "--quiet", "--only", "-m", message, "--"], paths].concat());
    }

    fn head(&self) -> String {
        self.git(&["rev-parse", "HEAD"])
    }

    fn read(&self, path: &str) -> String {
        fs::read_to_string(self.root.join(path))
            .unwrap_or_else(|error| panic!("read {path}: {error}"))
    }

    fn write(&self, path: &str, content: &str) {
        fs::write(self.root.join(path), content).unwrap();
    }

    fn checks(&self) -> String {
        fs::read_to_string(self.scratch.path().join("checks.log")).unwrap_or_default()
    }

    fn journal(&self, item: &str, phase: &str) -> String {
        let path = self
            .root
            .join(format!("src/.kvist-attempts/{item}-{phase}.jsonl"));
        match fs::read_to_string(&path) {
            Ok(content) => content,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => panic!("read {}: {error}", path.display()),
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            head: self.head(),
            index: self.git(&["ls-files", "--stage"]),
            queue: self.read("src/TODOS.yaml"),
            tracked: self.read(TRACKED),
            added: fs::read_to_string(self.root.join(ADDED)).ok(),
            evidence: [FIRST, SECOND]
                .into_iter()
                .flat_map(|item| PHASES.map(|(phase, _)| self.journal(item, phase)))
                .collect(),
        }
    }

    fn operator_state(&self) -> [String; 7] {
        [
            self.git(&["ls-files", "--stage", "--", "operator.txt", IMPL]),
            self.git(&["stash", "list", "--format=%H"]),
            self.git(&["for-each-ref", "--format=%(refname)", "refs/heads"]),
            self.git(&["rev-parse", "refs/heads/operator-anchor"]),
            self.read("operator.txt"),
            self.read("src/src/operator-note.txt"),
            self.read(IMPL),
        ]
    }

    fn assert_proposed_impl(&self, item: &str) {
        let review_name = format!("src/.kvist/continuous-reviews/{item}-compliance-review");
        let latest: Value =
            serde_json::from_str(&self.read(&format!("{review_name}.json"))).unwrap();
        let attempt = latest["attempt_id"].as_str().unwrap();
        let report_path = self.root.join(format!("{review_name}.{attempt}.json"));
        let report = fs::read_to_string(&report_path).unwrap();
        let markdown = fs::read_to_string(report_path.with_extension("md")).unwrap();
        let proposed = fs::read_dir(report_path.parent().unwrap())
            .unwrap()
            .map(Result::unwrap)
            .find(|entry| {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                name.ends_with(".IMPL.md")
                    && (report.contains(name.as_ref()) || markdown.contains(name.as_ref()))
            })
            .expect("the numbered compliance report must link its proposed IMPL.md");
        assert!(
            !fs::read_to_string(proposed.path())
                .unwrap()
                .trim()
                .is_empty(),
            "the proposed implementation record must be inspectable"
        );
    }

    fn assert_phase(&self, item: &str, phase: &str, expected: &str, diagnostic: &str) {
        assert_queue_phase(&self.read(QUEUE), item, phase, expected, diagnostic);
    }

    fn assert_unpublished_first(&self, tracked: &str) {
        assert_eq!(self.read(TRACKED), tracked);
        assert_eq!(
            self.git(&["show", &format!("HEAD:{TRACKED}")]),
            tracked.trim_end()
        );
        assert_eq!(
            self.git(&["show", &format!(":{TRACKED}")]),
            tracked.trim_end()
        );
        assert!(!self.root.join(ADDED).exists());
        assert!(self.git(&["ls-tree", "HEAD", "--", ADDED]).is_empty());
        assert!(self.git(&["ls-files", "--stage", "--", ADDED]).is_empty());
    }

    fn assert_retained_edits(&self) {
        // Check retention without depending on the private workspace layout.
        let objects = self.git(&["rev-list", "--objects", "--all"]);
        let sample = self.scratch.path().join("expected-shelf-content");
        for expected in [TRACKED_EDIT, ADDED_EDIT] {
            fs::write(&sample, expected).unwrap();
            let hash = self.git(&["hash-object", sample.to_str().unwrap()]);
            assert_eq!(self.git(&["cat-file", "-t", &hash]), "blob");
            assert!(
                !objects
                    .lines()
                    .any(|line| line.split_whitespace().next() == Some(&hash)),
                "the unpublished bytes ({hash}) are reachable from a Git ref"
            );
        }
    }
}

fn assert_queue_phase(queue: &str, item: &str, phase: &str, expected: &str, diagnostic: &str) {
    let id = format!("{item}-{phase}");
    let status = queue.split("\n  - id: ").skip(1).find_map(|task| {
        let (task_id, fields) = task.split_once('\n')?;
        (task_id.trim_matches('"') == id).then(|| {
            fields
                .lines()
                .find_map(|line| line.trim().strip_prefix("status: "))
        })?
    });
    assert_eq!(status, Some(expected), "{id} in the queue:\n{diagnostic}");
}

fn output_text(output: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

// Use the request's host mount sources, not the publishing checkout. The real
// applier still checks and performs each write from the broker's staged intent.
const RUNNER: &str = concat!(
    r#"#!/bin/sh
set -eu
printf '%s\n' "$1" >> '@SCRATCH@/runner-requests.log'
if [ "$1" = "--kvist-sandbox-probe-v1" ]; then
    runner_digest=$(sha256sum "$0" | cut -d' ' -f1)
    backend_digest=$(sha256sum '@BACKEND@' | cut -d' ' -f1)
    printf '{"protocol":"kvist-sandbox-probe-v1","protocol_version":1,"runner":{"path":"%s","digest":"sha256:%s"},"backend":{"kind":"bubblewrap","path":"%s","digest":"sha256:%s"},"capabilities":{"namespaces":{"mount":true,"network":true,"pid":true,"ipc":true,"uts":true,"user":true},"new_session":true,"parent_death_signal":true}}\n' "$0" "$runner_digest" '@BACKEND@' "$backend_digest"
    exit 0
fi
[ "$1" = "--kvist-sandbox-request-v1" ]
request=$(cat)
argv=$(printf '%s\n' "$request" | sed -n 's|.*"argv":\[\([^]]*\)\].*|\1|p')
source_for() {
    printf '%s\n' "$request" | tr '{}' '\n' |
        sed -n "\|\"destination\":\"$1\"|s|.*\"source\":\"\([^\"]*\)\".*|\1|p"
}
fixture_path() {
    [ -n "$1" ] && resolved=$(realpath -e -- "$1") || return 1
    case "$resolved" in
        '@SCRATCH@/'*) printf '%s\n' "$resolved" ;;
        *) printf 'path outside the disposable fixture: %s\n' "$resolved" >&2; return 1 ;;
    esac
}
source_dir() {
    for location in /workspace/component/src /rust/project/src/src /workspace/component /rust/project/src /rust/project; do
        mapped=$(source_for "$location")
        [ -n "$mapped" ] || continue
        case "$location" in
            /workspace/component|/rust/project/src) mapped="$mapped/src" ;;
            /rust/project) mapped="$mapped/src/src" ;;
        esac
        fixture_path "$mapped"
        return
    done
    printf 'no fixture source mount in the sandbox request\n' >&2
    return 1
}
check_source() {
    [ ! -e "$1/operator-note.txt" ] || {
        printf 'the task saw an uncommitted file from the publishing checkout\n' >&2
        return 1
    }
    first=$(cat "$1/first.txt")
    if [ -f "$1/first-added.txt" ]; then
        [ "$first" = 'private fixture tracked edit' ]
        [ "$(cat "$1/first-added.txt")" = 'private fixture new file' ]
        if [ -e "$1/second.txt" ]; then
            [ "$(cat "$1/second.txt")" = 'independent fixture result' ]
            printf 'first reverified on peer baseline\n'
        else
            printf 'first isolated\n'
        fi
    elif [ -f "$1/second.txt" ]; then
        [ "$first" = 'committed fixture baseline' ] ||
            [ "$first" = 'operator committed an overlapping edit' ]
        [ "$(cat "$1/second.txt")" = 'independent fixture result' ]
        printf 'second isolated\n'
    else
        [ "$first" = 'committed fixture baseline' ]
        printf 'baseline\n'
    fi
}
contract_result() {
    checked_source=$1
    set --
    for name in first_shelf_public_case second_shelf_public_case; do
        case "$argv" in
            *"\"${name}\""*) ;;
            *'"first_shelf_public_case"'*|*'"second_shelf_public_case"'*) continue ;;
        esac
        # The registered external suite (tests/src for the src component) is
        # mounted as its whole directory (f56d1d4 onward), so the case file
        # resolves directly inside the suite directory grant, not as its own
        # per-file destination grant.
        suite_dir=$(fixture_path "$(source_for "/rust/project/tests/src")")
        case_file=$(fixture_path "$suite_dir/$name.rs")
        if grep -Fq "fn $name()" "$case_file"; then
            set -- "$@" "$name"
        fi
    done
    case "$argv" in
        *'"--list"'*)
            for name in "$@"; do printf '%s: test\n' "$name"; done
            printf '\n%s tests, 0 benchmarks\n' "$#"
            ;;
        *)
            for name in "$@"; do
                case "$name" in
                    first_shelf_public_case)
                        if [ -f '@SCRATCH@/abort-first-contract' ]; then
                            exit 137
                        fi
                        if [ -f '@SCRATCH@/fail-first-contract' ]; then
                            printf '\nrunning 1 test\ntest %s ... FAILED\n\nthread \047%s\047 (42) panicked at tests/fixture.rs:1:1:\nfixture assertion failed\n\ntest result: FAILED. 0 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out\n' "$name" "$name"
                            return 101
                        fi
                        expected=first-added.txt
                        ;;
                    second_shelf_public_case) expected=second.txt ;;
                esac
                [ -f "$checked_source/$expected" ] || {
                    printf 'test %s ... FAILED (its source is missing)\n' "$name"
                    return 1
                }
            done
            if [ "$#" -eq 1 ]; then printf '\nrunning 1 test\n'; else printf '\nrunning %s tests\n' "$#"; fi
            for name in "$@"; do
                printf 'test %s ... ok\n' "$name"
                if [ -f "$checked_source/second.txt" ]; then
                    printf 'passed %s on peer baseline\n' "$name" >> '@SCRATCH@/checks.log'
                fi
            done
            printf '\ntest result: ok. %s passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n' "$#"
            ;;
    esac
}
case "$request" in
"#,
    include_str!("public_rustdoc.sh"),
    r#"
    *'authoring-apply'*)
        intent=$(fixture_path "$(source_for /workspace/authoring/intent.json)")
        mount=$(source_for /workspace/component/src)
        if [ -n "$mount" ]; then
            mount=$(fixture_path "$mount")
            exec '@KVIST@' authoring-apply --component "${mount%/*}" --intent-file "$intent"
        fi
        # A contract writer sees the external suite as component/tests, and
        # sees no component source. Recreate just that mount for the applier.
        suite=$(fixture_path "$(source_for /workspace/component/tests)")
        mirror='@SCRATCH@/contract-authoring'
        mkdir -p "$mirror/tests"
        cp -- "$suite/"*.rs "$mirror/tests/"
        '@KVIST@' authoring-apply --component "$mirror" --intent-file "$intent"
        for case_file in first_shelf_public_case.rs second_shelf_public_case.rs; do
            if ! cmp -s "$mirror/tests/$case_file" "$suite/$case_file"; then
                cp -- "$mirror/tests/$case_file" "$suite/$case_file"
            fi
        done
        ;;
    *'"fmt"]'*)
        ;;
    *'fixture-shelf-check'*|*'"fmt","--check"'*|*'"build","--offline","--locked"'*|*'"clippy","--offline","--locked"'*|*'"check","--offline","--locked"'*)
        source=$(source_dir)
        check_source "$source" >> '@SCRATCH@/checks.log'
        ;;
    *'"test","--offline","--locked"'*)
        source=$(source_dir)
        check_source "$source" >> '@SCRATCH@/checks.log'
        case "$argv" in
            *'"kvist-contract"'*) contract_result "$source" ;;
            *) printf 'test result: ok. 0 passed; 0 failed; 0 ignored; 0 measured; 0 filtered out\n' ;;
        esac
        ;;
    *) printf 'unexpected shelf fixture runner argv: %s\n' "$argv" >&2; exit 1 ;;
esac
"#,
);

enum FirstImplementation {
    Write,
    ReadOutside,
    NeedsInformation {
        report: String,
        calls: Arc<Mutex<Vec<&'static str>>>,
    },
}

impl FirstImplementation {
    fn record(&self, call: &'static str) {
        if let Self::NeedsInformation { calls, .. } = self {
            calls.lock().unwrap().push(call);
        }
    }
}

struct Gateway {
    address: SocketAddr,
    stop: Arc<AtomicBool>,
    unblock: Arc<AtomicBool>,
    inferences: Arc<AtomicUsize>,
    authoring_turns: Arc<AtomicUsize>,
    worker: Option<JoinHandle<()>>,
}

impl Gateway {
    fn start() -> Self {
        Self::start_with(FirstImplementation::Write)
    }

    fn start_with(first: FirstImplementation) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let stop = Arc::new(AtomicBool::new(false));
        let unblock = Arc::new(AtomicBool::new(false));
        let inferences = Arc::new(AtomicUsize::new(0));
        let authoring_turns = Arc::new(AtomicUsize::new(0));
        let shutdown = Arc::clone(&stop);
        let released = Arc::clone(&unblock);
        let requests = Arc::clone(&inferences);
        let authoring = Arc::clone(&authoring_turns);
        let worker = thread::spawn(move || {
            for stream in listener.incoming() {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                answer(stream.unwrap(), &released, &requests, &authoring, &first);
            }
        });
        Self {
            address,
            stop,
            unblock,
            inferences,
            authoring_turns,
            worker: Some(worker),
        }
    }

    fn turns(&self) -> usize {
        self.inferences.load(Ordering::SeqCst)
    }
}

impl Drop for Gateway {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = TcpStream::connect(self.address);
        if let Some(worker) = self.worker.take() {
            let result = worker.join();
            if !thread::panicking() {
                result.unwrap();
            }
        }
    }
}

fn answer(
    mut stream: TcpStream,
    unblock: &AtomicBool,
    requests: &AtomicUsize,
    authoring: &AtomicUsize,
    first: &FirstImplementation,
) {
    stream
        .set_read_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    stream
        .set_write_timeout(Some(Duration::from_secs(3)))
        .unwrap();
    let mut reader = BufReader::new(&mut stream);
    let mut request = String::new();
    if reader.read_line(&mut request).unwrap() == 0 {
        return;
    }
    let mut line = String::new();
    let mut length = 0;
    loop {
        line.clear();
        if reader.read_line(&mut line).unwrap() == 0 || line.trim().is_empty() {
            break;
        }
        if let Some((name, value)) = line.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            length = value.trim().parse().unwrap();
        }
    }
    assert!(length <= 128 * 1024, "oversized fixture request");
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let (status, content_type, response) = if request.starts_with("GET /models ") {
        (
            "200 OK",
            "application/json",
            json!({"data":[{"id":"shelf-fixture-model","meta":{"n_ctx":131072}}]}).to_string(),
        )
    } else if request.starts_with("POST /chat/completions ")
        || request.starts_with("POST /v1/chat/completions ")
    {
        requests.fetch_add(1, Ordering::SeqCst);
        let body: Value = serde_json::from_slice(&body).unwrap();
        let message = model_reply(&body, unblock.load(Ordering::SeqCst), authoring, first);
        let reason = if message["tool_calls"].is_array() {
            "tool_calls"
        } else {
            "stop"
        };
        if body["stream"] == true {
            let chunk = json!({"choices":[{"index":0,"delta":message,"finish_reason":reason}]});
            (
                "200 OK",
                "text/event-stream",
                format!("data: {chunk}\n\ndata: [DONE]\n\n"),
            )
        } else {
            let response =
                json!({"choices":[{"index":0,"message":message,"finish_reason":reason}]});
            ("200 OK", "application/json", response.to_string())
        }
    } else {
        ("404 Not Found", "application/json", "{}".into())
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{response}",
        response.len()
    );
}

fn test_name(item: &str) -> String {
    format!("{}_public_case", item.replace('-', "_"))
}

fn model_reply(
    body: &Value,
    unblocked: bool,
    authoring: &AtomicUsize,
    first: &FirstImplementation,
) -> Value {
    let text = |content: &str| json!({"role":"assistant","content":content});
    let messages = body["messages"].as_array().unwrap();
    let prompt = messages
        .iter()
        .filter(|message| matches!(message["role"].as_str(), Some("system" | "user")))
        .filter_map(|message| message["content"].as_str())
        .collect::<Vec<_>>()
        .join("\n");
    let can_write = body["tools"].as_array().is_some_and(|tools| {
        tools
            .iter()
            .any(|tool| tool["function"]["name"] == "write_file")
    });
    if !can_write {
        if let FirstImplementation::NeedsInformation { report, .. } = first
            && prompt.contains("decision-task-refinement")
        {
            let tools = &body["tools"];
            assert!(
                tools.is_null() || tools.as_array().is_some_and(Vec::is_empty),
                "{tools}"
            );
            first.record("architect");
            return text(&json!({"report":report,"decision_required":false}).to_string());
        }
        // A malformed source-only review has no uncertain write effects.
        let request = body.to_string();
        if !unblocked
            && request.contains("source-only-security")
            && request.contains("first-shelf-security-audit")
        {
            return text("The fixture audit cannot supply its report yet.");
        }
        return text(r#"{"report":"Fixture evidence observed.","decision_required":false}"#);
    }
    let turn = authoring.fetch_add(1, Ordering::SeqCst);
    let had_call = |id: &str| {
        messages
            .iter()
            .any(|message| message["role"] == "tool" && message["tool_call_id"] == id)
    };
    let tool = |id: &str, name: &str, args: Value| {
        json!({
            "role":"assistant",
            "tool_calls":[{"index":0,"id":id,"type":"function",
                "function":{"name":name,"arguments":args.to_string()}}]
        })
    };
    let write = |id: &str, path: &str, content: &str| {
        tool(
            id,
            "write_file",
            json!({"destination":path,"content":content}),
        )
    };
    if prompt.contains("first-shelf-implement-code") {
        match first {
            FirstImplementation::Write => {}
            FirstImplementation::ReadOutside => {
                return tool(
                    &format!("outside-read-{turn}"),
                    "read_file",
                    json!({"path":"/outside/fixture.rs"}),
                );
            }
            FirstImplementation::NeedsInformation { .. } => {
                assert!(
                    !had_call("need-fixture-input"),
                    "an information request must end the developer attempt"
                );
                let guidance = if let Some(response) = messages.iter().find(|message| {
                    message["role"] == "tool" && message["tool_call_id"] == "read-handoff"
                }) {
                    response["content"].as_str().unwrap()
                } else if prompt.contains("ARCHITECT_HANDOFF.json") {
                    return tool(
                        "read-handoff",
                        "read_file",
                        json!({"path":"ARCHITECT_HANDOFF.json"}),
                    );
                } else {
                    &prompt
                };
                let guided = [HANDOFF_CHANGE, HANDOFF_EXAMPLE, HANDOFF_CHECK]
                    .iter()
                    .all(|instruction| guidance.contains(instruction));
                first.record(if guided {
                    "guided developer"
                } else {
                    "developer"
                });
                return tool(
                    "need-fixture-input",
                    "request_information",
                    json!({
                        "need":"The identifier of the approved fixture sample.",
                        "checked":"The task description does not name a sample.",
                        "unblocks":"Selecting the sample to use in the first implementation."
                    }),
                );
            }
        }
    }
    let written = if let Some(item) = [FIRST, SECOND]
        .into_iter()
        .find(|item| prompt.contains(&format!("{item}-contract-tests")))
    {
        let name = test_name(item);
        let path = format!("tests/{name}.rs");
        if !had_call("write-contract") {
            return write(
                "write-contract",
                &path,
                &format!("#[test]\nfn {name}() {{}}\n"),
            );
        }
        vec![path]
    } else if prompt.contains("first-shelf-implement-code") {
        if !had_call("write-tracked") {
            return write("write-tracked", "src/first.txt", TRACKED_EDIT);
        }
        if !had_call("write-added") {
            return write("write-added", "src/first-added.txt", ADDED_EDIT);
        }
        vec!["src/first.txt".to_owned(), "src/first-added.txt".to_owned()]
    } else if prompt.contains("second-shelf-implement-code") {
        if !had_call("write-peer") {
            first.record("independent developer");
            return write("write-peer", "src/second.txt", PEER_EDIT);
        }
        vec!["src/second.txt".to_owned()]
    } else {
        panic!("unexpected fixture authoring phase: {prompt}");
    };
    tool(
        "report-fixture",
        "report_result",
        json!({
            "summary":"The fixture edits are ready.",
            "evidence":written.iter().map(|path| json!({"path":path,"observation":"Written by the fixture."})).collect::<Vec<_>>()
        }),
    )
}
