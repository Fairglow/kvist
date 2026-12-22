use super::*;
use serde_json::json;

fn draft(reference: &str) -> Value {
    let stage = json!({
        "description":"Limit work to the local status renderer and its tests.",
        "expected_outcome":"Record the named check for empty queue output and its result."
    });
    json!({
        "schema_version":1,
        "rationale":"Keep empty and blocked queues distinguishable.",
        "items":[{
            "id":"empty-queue-output",
            "title":"Distinguish empty queue output",
            "context":"The current task listing has no explicit empty-state fixture.",
            "purpose":"Help operators know why there is no ready work.",
            "requirements":[reference],
            "regression_tests":["empty_queue_output"],
            "contract_tests":stage,
            "implement_code":stage,
            "source_review":stage,
            "security_audit":stage,
            "compliance_review":stage
        }]
    })
}

fn stage(fixture: &Fixture, body: Value) -> Result<super::super::super::Output> {
    fs::write(fixture.project.path().join("Cargo.lock"), "version = 4\n").unwrap();
    let file = fixture.project.path().join("idea.json");
    fs::write(&file, body.to_string()).unwrap();
    super::super::super::planning::stage(
        fixture.project.path(),
        Path::new("."),
        None,
        Some(&file),
        Some("Explicit offline review exception"),
    )
}

#[test]
fn fresh_queue_plans_require_exact_approval_and_schedule_only() {
    let fixture = Fixture::new();
    let path = fixture.component().join("TODOS.yaml");
    let mut before = fixture.input().queue;
    before.tasks.clear();
    let before_text = serialize(&before).unwrap();
    fs::write(&path, &before_text).unwrap();
    let mut body = draft("REQUIREMENTS.md#Functional-requirements");
    body["items"][0]["implement_code"]["required_read_paths"] = json!(["src/status.rs"]);
    body["items"][0]["contract_tests"]["required_read_paths"] = json!(["tests/contract.rs"]);
    body["items"][0]["regression_tests"] = json!(["status::empty_queue_output"]);
    let staged = stage(&fixture, body).unwrap();
    let id = staged.plan_id.as_deref().unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), before_text);
    assert_eq!(staged.actions.len(), 1);
    assert!(staged.message.contains("kvist task apply . "));
    assert!(staged.message.contains("### `empty-queue-output`"));
    assert!(!staged.message.contains("empty-queue-output-contract-tests"));
    let (implementation, remaining) = staged
        .message
        .split_once("**public contract tests**")
        .unwrap();
    let (contract, reviews) = remaining.split_once("**source review**").unwrap();
    assert!(implementation.contains("Required read paths:\n  - src/status.rs"));
    assert!(!implementation.contains("status::empty_queue_output"));
    assert!(contract.contains("Required read paths:\n  - tests/contract.rs"));
    assert!(contract.contains("Named regression tests:\n  - status::empty_queue_output"));
    assert!(!reviews.contains("Required read paths:"));
    assert!(apply(fixture.project.path(), Path::new("."), id, "wrong").is_err());
    let plan = load_plan(fixture.project.path(), Path::new("."), id).unwrap();
    assert_eq!(plan.input.files["TODOS.yaml"], before_text);
    assert_eq!(plan.review.report, "Explicit offline review exception");
    assert!(plan.review.exception);
    super::super::super::execute(
        fixture.project.path(),
        Path::new("."),
        Some(Action::Do {
            number: staged.actions[0].number,
        }),
    )
    .unwrap();
    let queue = parse(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(
        queue
            .tasks
            .iter()
            .map(|task| task.id.as_str())
            .collect::<Vec<_>>(),
        [
            "empty-queue-output-implement-code",
            "empty-queue-output-contract-tests",
            "empty-queue-output-source-review",
            "empty-queue-output-security-audit",
            "empty-queue-output-compliance-review",
        ]
    );
    for (index, task) in queue.tasks.iter().enumerate() {
        assert_eq!(task.status, TaskStatus::Pending);
        assert_eq!(task.public_id(), "empty-queue-output");
        assert!(task.acceptance_id.is_none());
        assert!(task.timestamps.completed_at.is_none());
        if index != 0 {
            assert_eq!(task.depends_on, [queue.tasks[index - 1].id.clone()]);
        }
    }
}

#[test]
fn standalone_preflight_rejects_unknown_references_and_model_owned_state() {
    let fixture = Fixture::new();
    for reference in [
        "REQUIREMENTS.md#Missing",
        "../REQUIREMENTS.md#Functional-requirements",
        "CONTRACT.md#Consumer-visible-contract",
    ] {
        assert!(stage(&fixture, draft(reference)).is_err(), "{reference}");
    }
    let mut invalid = draft("REQUIREMENTS.md#Functional-requirements");
    invalid["items"][0]["contract_tests"]["status"] = json!("completed");
    assert!(stage(&fixture, invalid).is_err());
    assert_eq!(fixture.input().queue.tasks.len(), 4);
}

#[test]
fn invalid_draft_never_reaches_advisory_review() {
    let fixture = Fixture::new();
    fs::write(fixture.project.path().join("Cargo.lock"), "version = 4\n").unwrap();
    let mut body = draft("REQUIREMENTS.md#Functional-requirements");
    body["items"][0]["requirements"] = json!([]);
    let mut calls = Vec::new();
    let result = super::super::super::planning::stage_with(
        fixture.project.path(),
        Path::new("."),
        Some("Distinguish empty queues"),
        None,
        None,
        |_, _, phase, _, _| {
            calls.push(phase);
            Ok(body.to_string())
        },
    );
    let error = result.unwrap_err().to_string();
    assert!(
        error.contains("needs a local REQUIREMENTS.md locator"),
        "{error}"
    );
    assert_eq!(calls, ["decision-queue-plan"]);
}

#[test]
fn standalone_apply_rejects_drift_and_preserves_a_paused_task() {
    let fixture = Fixture::new();
    let before = fixture.input().queue;
    let staged = stage(&fixture, draft("REQUIREMENTS.md#Functional-requirements")).unwrap();
    let path = fixture.component().join("TODOS.yaml");
    let original = fs::read_to_string(&path).unwrap();
    fs::write(&path, format!("{original}\n# External change\n")).unwrap();
    let approval = staged.approval.as_deref().unwrap();
    let id = staged.plan_id.as_deref().unwrap();
    assert!(apply(fixture.project.path(), Path::new("."), id, approval).is_err());
    fs::write(&path, original).unwrap();
    apply(fixture.project.path(), Path::new("."), id, approval).unwrap();
    let after = parse(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(&after.tasks[..before.tasks.len()], before.tasks);
}

#[test]
fn manual_idea_draft_previews_exact_work_and_apply_preserves_prior_state() {
    let fixture = Fixture::new();
    fs::write(fixture.project.path().join("Cargo.lock"), "version = 4\n").unwrap();
    let before = fixture.input();
    let staged = super::super::super::planning::stage_with(
        fixture.project.path(),
        Path::new("."),
        Some("Distinguish empty queues in the task listing"),
        None,
        None,
        |_, _, phase, brief, _| match phase {
            "decision-queue-plan" => {
                assert_eq!(
                    brief["human_request"],
                    "Distinguish empty queues in the task listing"
                );
                Ok(draft("REQUIREMENTS.md#Functional-requirements").to_string())
            }
            "decision-intent-review" => Ok("Advisory: the proposed scope is bounded.".to_owned()),
            _ => panic!("unexpected phase {phase}"),
        },
    )
    .unwrap();
    let id = staged.plan_id.as_deref().unwrap();
    let approval = staged.approval.as_deref().unwrap();
    // The preview emphasizes the added delivery and carries the exact approval.
    assert!(staged.message.contains("### `empty-queue-output`"));
    // It emphasizes added work only; historical task text is never replayed.
    assert!(!staged.message.contains("scope-write-tests"));
    assert!(!staged.message.contains("Choose the revised scope"));
    assert!(
        staged
            .message
            .contains(&format!("kvist task apply . {id} --approve {approval}")),
        "{}",
        staged.message
    );
    assert_eq!(staged.actions.len(), 1);
    // Staging changed no controlled file.
    assert_eq!(fixture.input().files, before.files);
    let path = fixture.component().join("TODOS.yaml");
    let original = fs::read_to_string(&path).unwrap();
    // A non-exact approval never schedules the work.
    assert!(apply(fixture.project.path(), Path::new("."), id, "wrong").is_err());
    // Stale captured inputs refuse; a new plan is required.
    fs::write(&path, format!("{original}\n# External change\n")).unwrap();
    assert!(apply(fixture.project.path(), Path::new("."), id, approval).is_err());
    fs::write(&path, &original).unwrap();
    // Exact apply preserves every prior task and guides the operator onward.
    let output =
        super::super::super::planning::apply(fixture.project.path(), Path::new("."), id, approval)
            .unwrap();
    assert!(
        output.message.contains("kvist task next"),
        "{}",
        output.message
    );
    let after = parse(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(&after.tasks[..before.queue.tasks.len()], before.queue.tasks);
    assert!(after.tasks.len() > before.queue.tasks.len());
}

#[test]
fn large_realistic_queue_can_stage_and_apply_without_exceeding_input_bounds() {
    let fixture = Fixture::new();
    let path = fixture.component().join("TODOS.yaml");
    let mut before = fixture.input().queue;
    for index in 0..100 {
        let mut task = before.tasks[0].clone();
        task.id = format!("historical-{index}-write-tests");
        task.status = TaskStatus::Completed;
        task.blocked_reason = None;
        task.timestamps.completed_at = Some(task.timestamps.updated_at.clone());
        task.context = "Prior fixture details. ".repeat(240).trim_end().to_owned();
        task.expected_outcome = "Prior outcome details. ".repeat(140).trim_end().to_owned();
        before.tasks.push(task);
    }
    let text = serialize(&before).unwrap();
    // The queue itself must stay readable (within MAX_FILE); the staged
    // plan embeds the queue and its outputs, so it may exceed it.
    assert!(text.len() > 800 * 1024 && text.len() <= MAX_FILE as usize);
    fs::write(&path, text).unwrap();
    let staged = stage(&fixture, draft("REQUIREMENTS.md#Functional-requirements")).unwrap();
    let id = staged.plan_id.as_deref().unwrap();
    assert!(
        fs::metadata(
            fixture
                .component()
                .join(DIRECTORY)
                .join(format!("{id}.json"))
        )
        .unwrap()
        .len()
            > MAX_FILE
    );
    apply(
        fixture.project.path(),
        Path::new("."),
        id,
        staged.approval.as_deref().unwrap(),
    )
    .unwrap();
    let after = parse(&fs::read_to_string(path).unwrap()).unwrap();
    assert_eq!(&after.tasks[..before.tasks.len()], before.tasks);
}

#[test]
fn idea_is_reviewed_after_local_intent_edits_are_materialized() {
    let fixture = Fixture::new();
    fs::write(fixture.project.path().join("Cargo.lock"), "version = 4\n").unwrap();
    let before = fixture.input();
    let mut body = draft("REQUIREMENTS.md#REQ-EMPTY-QUEUE");
    body["document_edits"] = json!([{
        "path":"REQUIREMENTS.md",
        "before":before.files["REQUIREMENTS.md"],
        "after":format!("{}\n### REQ-EMPTY-QUEUE\n\nShow a distinct message for an empty queue.\n", before.files["REQUIREMENTS.md"])
    }]);
    let mut calls = Vec::new();
    let output = super::super::super::planning::stage_with(
        fixture.project.path(),
        Path::new("."),
        Some("Distinguish empty queues"),
        None,
        None,
        |_, _, phase, brief, files| {
            calls.push(phase);
            assert!(!files.contains_key("src/lib.rs"));
            match phase {
                "decision-queue-plan" => {
                    assert_eq!(brief["human_request"], "Distinguish empty queues");
                    assert!(files.contains_key("TASK_GRAPH.json"));
                    Ok(body.to_string())
                }
                "decision-intent-review" => {
                    assert!(!brief.to_string().contains("### REQ-EMPTY-QUEUE"));
                    assert!(brief.get("rationale").is_none());
                    assert_eq!(
                        files["PROPOSED_RATIONALE.md"],
                        body["rationale"].as_str().unwrap()
                    );
                    assert!(files["REQUIREMENTS.md"].contains("### REQ-EMPTY-QUEUE"));
                    assert!(files["TASK_PROJECTION"].contains("empty-queue-output-contract-tests"));
                    Ok("Advisory: the scope is testable.".to_owned())
                }
                _ => panic!("unexpected phase {phase}"),
            }
        },
    )
    .unwrap();
    assert_eq!(calls, ["decision-queue-plan", "decision-intent-review"]);
    assert_eq!(fixture.input().files, before.files);
    assert!(output.message.contains("the scope is testable"));
    let id = output.plan_id.as_deref().unwrap();
    let approval = output.approval.as_deref().unwrap();
    assert!(
        transaction::apply(
            fixture.project.path(),
            Path::new("."),
            id,
            approval,
            Some(1)
        )
        .is_err()
    );
    assert!(ensure_no_pending(&fixture.component()).is_err());
    apply(fixture.project.path(), Path::new("."), id, approval).unwrap();
    assert!(ensure_no_pending(&fixture.component()).is_ok());
    let after = fixture.input();
    assert!(after.files["REQUIREMENTS.md"].contains("### REQ-EMPTY-QUEUE"));
    assert_eq!(
        &after.queue.tasks[..before.queue.tasks.len()],
        before.queue.tasks
    );
}

#[test]
fn a_later_work_item_depends_on_the_prerequisite_public_delivery() {
    let fixture = Fixture::new();
    let phase = json!({
        "description":"Limit work to the local status renderer and its tests.",
        "expected_outcome":"Record the named check for blocked queue output and its result."
    });
    let body = json!({
        "schema_version":1,
        "rationale":"Keep empty and blocked queues distinguishable.",
        "items":[
            {
                "id":"empty-queue-output",
                "title":"Distinguish empty queue output",
                "context":"The current task listing has no explicit empty-state fixture.",
                "purpose":"Help operators know why there is no ready work.",
                "requirements":["REQUIREMENTS.md#Functional-requirements"],
                "regression_tests":["empty_queue_output"],
                "contract_tests":phase,
                "implement_code":phase,
                "source_review":phase,
                "security_audit":phase,
                "compliance_review":phase
            },
            {
                "id":"blocked-queue-output",
                "title":"Distinguish blocked queue output",
                "context":"Blocked tasks must name their recorded reason.",
                "purpose":"Help operators act on blocked work.",
                "requirements":["REQUIREMENTS.md#Functional-requirements"],
                "regression_tests":["blocked_queue_output"],
                "depends_on":["empty-queue-output"],
                "contract_tests":phase,
                "implement_code":phase,
                "source_review":phase,
                "security_audit":phase,
                "compliance_review":phase
            }
        ]
    });
    let staged = stage(&fixture, body).unwrap();
    let id = staged.plan_id.as_deref().unwrap();
    let plan = load_plan(fixture.project.path(), Path::new("."), id).unwrap();
    let queue = parse(&plan.outputs["TODOS.yaml"]).unwrap();
    let by_id = |id: &str| queue.tasks.iter().find(|t| t.id == id).unwrap();
    // The second item's implementation must wait for the first item's full
    // public delivery, which ends at its compliance review.
    assert_eq!(
        by_id("blocked-queue-output-implement-code").depends_on,
        vec!["empty-queue-output-compliance-review".to_owned()]
    );
    // The first item's chain is self-contained and ready to start.
    assert!(
        by_id("empty-queue-output-implement-code")
            .depends_on
            .is_empty()
    );
    assert_eq!(
        by_id("empty-queue-output-contract-tests").depends_on,
        vec!["empty-queue-output-implement-code".to_owned()]
    );
    // The second item's own phases chain after its implementation.
    assert_eq!(
        by_id("blocked-queue-output-contract-tests").depends_on,
        vec!["blocked-queue-output-implement-code".to_owned()]
    );
    // Scheduling only; nothing ran and one numbered approval was published.
    // The single action is the exact schedule-apply command, surfaced verbatim
    // in the message's numbered responses (not an execution entry point).
    assert_eq!(staged.actions.len(), 1);
    let command = &staged.actions[0].command;
    assert!(command.starts_with("kvist task apply "), "{command}");
    assert!(command.contains(" --approve "), "{command}");
    assert!(staged.message.contains(command), "{command}");
}
