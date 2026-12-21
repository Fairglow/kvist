//! Task-commands shim over [`crate::run_reporting`]: the per-phase
//! diagnostics emitted while a continuous run advances through tasks.
//!
//! The shared presentation helpers live in [`crate::run_reporting`] so the
//! sandbox verification stages and the task runner narrate with one
//! vocabulary. This module keeps the `phase`/`reason` entry points that the
//! continuous runner already calls.

pub(super) use crate::run_reporting::task_start;

use super::{Task, TaskContext};

pub(super) fn phase(context: &TaskContext, task: &Task, state: &str, detail: &str) {
    blad::diagnostic!(
        "Task `{}` in `{}` ({}): {state}. {detail}",
        task.public_id(),
        context.component_path.display(),
        task.phase_label(),
    );
}

pub(super) fn reason(reason: Option<&str>) -> String {
    reason
        .and_then(|text| text.lines().next())
        .filter(|line| !line.trim().is_empty())
        .map_or_else(String::new, |line| format!(" {}", excerpt(line)))
}

pub(super) fn contract_failure(result: &super::VerificationResult) -> String {
    let mut summary = "Authoring finished; public contract tests failed.".to_owned();
    let failed_case = result.stdout.lines().find_map(|line| {
        line.strip_prefix("test ")
            .and_then(|line| line.strip_suffix(" ... FAILED"))
    });
    if let Some(case) = failed_case {
        summary.push_str(&format!(" Failing test: {}.", excerpt(case)));
        // Libtest follows this test's panic location with the assertion diagnostic.
        let panic = format!("thread '{case}'");
        if let Some(assertion) = result
            .stdout
            .lines()
            .skip_while(|line| !line.starts_with(&panic) || !line.contains(" panicked at "))
            .nth(1)
            .filter(|line| !line.trim().is_empty())
        {
            summary.push_str(&format!(" {}", excerpt(assertion)));
        }
    }
    summary
}

fn excerpt(line: &str) -> String {
    crate::bark::truncate(&crate::presentation::sanitize(line.trim()), 180)
}
