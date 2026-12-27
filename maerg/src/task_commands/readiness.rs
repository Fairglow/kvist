//! Pre-dispatch readiness gate for contract-test phases.
//!
//! A public contract test can only be written against facts that are
//! reachable in the brokered authoring scope: approved intent, the
//! public test suite, and the task's declared `required_read_paths`.
//! When a contract-test phase declares no `required_read_paths` and
//! the host suite carries no public-inputs fixture, the agent would
//! have to guess invocations, exit codes, or interaction sequences
//! from implementation internals — exactly the failure mode that
//! cost a 23-minute attempt before deferring. This gate detects that
//! shape up front, in seconds, and defers with a precise missing-input
//! note instead of dispatching a developer attempt.
//!
//! The gate is deliberately narrow: it only fires when the task has
//! zero declared read paths *and* the suite has no `public-inputs.md`.
//! A task that declares its inputs, or a suite that documents them, is
//! dispatched normally. It never blocks implementation, test, or
//! review phases.

use std::path::Path;

use crate::task_queue::{Task, TaskKind};

/// The public-inputs fixture name every contract suite may carry.
const PUBLIC_INPUTS: &str = "public-inputs.md";

/// Returns a precise missing-input reason when `task` should not be
/// dispatched, or `None` when it is ready. `suite_dir` is the host
/// contract suite directory (`tests/<component>/`), when one exists.
pub(crate) fn contract_test_readiness(task: &Task, suite_dir: Option<&Path>) -> Option<String> {
    if task.kind != TaskKind::ContractTest {
        return None;
    }
    if !task.required_read_paths.is_empty() {
        return None;
    }
    let has_fixture = suite_dir.is_some_and(|suite| {
        std::fs::symlink_metadata(suite.join(PUBLIC_INPUTS))
            .is_ok_and(|metadata| metadata.is_file())
    });
    if has_fixture {
        return None;
    }
    Some(format!(
        "contract-test phase `{}` declares no `required_read_paths` and the host suite has no \
         `{PUBLIC_INPUTS}` fixture: the public invocations, expected exit codes, and interaction \
         sequences it must assert are not reachable in the brokered authoring scope. Supply \
         them as approved authoring guidance, add the fixture to the host suite, or declare \
         `required_read_paths` on the task before dispatching; do not infer them from \
         implementation internals.",
        task.id
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_queue::{TaskStatus, TaskTimestamps, Timestamp};

    fn task(kind: TaskKind, required_read_paths: Vec<String>) -> Task {
        Task {
            id: "example-contract-tests".into(),
            item: None,
            title: "Example".into(),
            description: "Do it.".into(),
            context: "Why.".into(),
            purpose: "Value.".into(),
            expected_outcome: "Done.".into(),
            regression_tests: vec!["contract_example".into()],
            required_read_paths,
            kind,
            status: TaskStatus::Pending,
            depends_on: Vec::new(),
            requirements: vec!["CONTRACT.md#example".into()],
            timestamps: TaskTimestamps {
                created_at: Timestamp::default_instant(),
                updated_at: Timestamp::default_instant(),
                completed_at: None,
                recovered: false,
            },
            blocked_reason: None,
            recovery_state: None,
            acceptance_id: None,
            disposition: None,
        }
    }

    #[test]
    fn contract_test_without_inputs_or_fixture_is_not_ready() {
        let reason = contract_test_readiness(&task(TaskKind::ContractTest, Vec::new()), None);
        assert!(reason.unwrap().contains("public-inputs.md"));
    }

    #[test]
    fn declared_read_paths_make_it_ready() {
        assert!(
            contract_test_readiness(
                &task(TaskKind::ContractTest, vec!["tests/contract.rs".into()]),
                None
            )
            .is_none()
        );
    }

    #[test]
    fn public_inputs_fixture_makes_it_ready() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join(PUBLIC_INPUTS), "# inputs\n").unwrap();
        assert!(
            contract_test_readiness(&task(TaskKind::ContractTest, Vec::new()), Some(dir.path()))
                .is_none()
        );
    }

    #[test]
    fn other_kinds_are_always_ready() {
        assert!(
            contract_test_readiness(&task(TaskKind::Implementation, Vec::new()), None).is_none()
        );
        assert!(contract_test_readiness(&task(TaskKind::SourceReview, Vec::new()), None).is_none());
    }
}
