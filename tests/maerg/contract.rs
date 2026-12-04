//! Public Maerg contract integration cases.

#[cfg(target_os = "linux")]
mod detached_task_shelves;
#[cfg(target_os = "linux")]
mod protected_authoring;

#[test]
fn task_queue_uses_implementation_then_contract_tests() {
    let task = |id, kind, depends_on| {
        format!(
            r#"  - id: {id}
    title: Check the public queue contract
    description: Exercise the documented task ordering.
    context: This is an independent integration fixture.
    purpose: Protect queue consumers from incompatible lifecycle changes.
    expected_outcome: The implementation precedes the public tests.
    kind: {kind}
    status: pending
    depends_on: {depends_on}
    requirements: [REQUIREMENTS.md#REQ-TASK-QUEUE]
    timestamps:
      created_at: 2026-11-29T12:00:00Z
      updated_at: 2026-11-29T12:00:00Z
      completed_at: null
    blocked_reason: null
"#
        )
    };
    let header = r#"schema_version: 1
component:
  requirements_revision: sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
  contract_revision: sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
  design_revision: sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc
  parent_contract: null
  revalidation:
    state: current
    checked_at: 2026-11-29T12:00:00Z
    stale_since: null
    causes: []
tasks:
"#;
    let implementation = task("implement-code", "implementation", "[]");
    let independent = task(
        "contract-tests",
        "contract-test\n    regression_tests: [task_queue_uses_implementation_then_contract_tests]",
        "[implement-code]",
    );
    let ready = format!("{header}{implementation}{independent}");
    assert!(maerg::task_queue::parse(&ready).is_ok());
    let bad = format!(
        "{header}{implementation}{}",
        independent.replace("[implement-code]", "[]")
    );
    let error = maerg::task_queue::parse(&bad).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("must depend on a preceding implementation task")
    );
}
