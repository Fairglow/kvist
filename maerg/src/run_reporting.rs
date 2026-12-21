//! Human-facing narration for task runs: start/end boundaries, per-phase
//! outcomes, and verification summaries.
//!
//! These helpers are presentation only. They never change task disposition,
//! evidence, or approval authority; every string they emit is a diagnostic on
//! stderr (via [`blad::diagnostic!`]) or a Markdown fragment for the final
//! report. The rules they encode:
//!
//! - A run is bracketed by a `▶` start line and a `■` end line carrying the
//!   outcome, so start and end are scannable even in a long scrollback.
//! - Every end line names the phase that failed, when it failed.
//! - No leading blank line is ever emitted: diagnostics are single lines
//!   separated by the renderer's own spacing, never by hand-added `\n`s.
//! - Verification stages announce start and end; the end names the stage and
//!   its test counts when the runner reported them.
//!
//! `task_start` is re-exported through the task-commands namespace so
//! existing callers keep one import site; the continuous runner's
//! per-phase `phase`/`reason` diagnostics live alongside that shim.

use std::time::Duration;

use crate::presentation;

/// How a task run ended, for its closing boundary line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RunOutcome {
    /// The task reached `completed` (or a phase of it did).
    Success,
    /// The run stopped without completing the task.
    Failed,
    /// The run was cancelled/interrupted by the operator or a shutdown.
    Cancelled,
    /// The task is paused for a human decision; not a failure.
    AwaitingDecision,
    /// The task was deferred to a later run (pending again).
    Deferred,
}

impl RunOutcome {
    /// The one-word label used in end-of-run lines.
    pub fn label(self) -> &'static str {
        match self {
            Self::Success => "success",
            Self::Failed => "failed",
            Self::Cancelled => "cancelled",
            Self::AwaitingDecision => "awaiting decision",
            Self::Deferred => "deferred",
        }
    }

    /// Whether the outcome is a failure (as opposed to a pause/deferral).
    pub fn is_failure(self) -> bool {
        matches!(self, Self::Failed)
    }
}

/// Formats an elapsed duration for boundary lines: seconds under a minute,
/// minutes and seconds under an hour, hours and minutes beyond that.
pub fn format_elapsed(duration: Duration) -> String {
    let secs = duration.as_secs();
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m {}s", secs / 60, secs % 60)
    } else {
        format!("{}h {}m", secs / 3600, (secs % 3600) / 60)
    }
}

/// Announces the start of a task run. `phase` is the task's phase label
/// (e.g. `implementation`), `detail` an optional attempt/role suffix.
pub fn task_start(public_id: &str, phase: &str, detail: &str) {
    let detail = detail.trim();
    if detail.is_empty() {
        blad::diagnostic!("▶ Starting task `{public_id}` ({phase})…");
    } else {
        blad::diagnostic!("▶ Starting task `{public_id}` ({phase}) — {detail}");
    }
}

/// Announces the end of a task run, naming the outcome and, on failure, the
/// phase that failed. The end line is always the last diagnostic of the run.
pub fn task_end(
    public_id: &str,
    outcome: RunOutcome,
    failed_phase: Option<&str>,
    elapsed: Duration,
) {
    let elapsed = format_elapsed(elapsed);
    match (outcome, failed_phase) {
        (RunOutcome::Failed, Some(phase)) => {
            blad::diagnostic!("■ Task `{public_id}` failed in {phase} ({elapsed}).");
        }
        (RunOutcome::Failed, None) => {
            blad::diagnostic!("■ Task `{public_id}` failed ({elapsed}).");
        }
        _ => {
            blad::diagnostic!("■ Task `{public_id}` {} ({elapsed}).", outcome.label());
        }
    }
}

/// Announces the start of verification, before any stage runs.
pub fn verification_start(command: &str) {
    blad::diagnostic!("▶ Verifying: {command}");
}

/// Announces the end of one verification stage, naming the stage and its
/// result. `stats` is a short, already-formatted fragment such as
/// `12 passed, 1 failed` (empty when the stage reported no counts).
pub fn verification_end(stage: &str, success: bool, stats: &str) {
    let stats = stats.trim();
    if success {
        if stats.is_empty() {
            blad::diagnostic!("■ {stage} passed.");
        } else {
            blad::diagnostic!("■ {stage} passed ({stats}).");
        }
    } else if stats.is_empty() {
        blad::diagnostic!("■ {stage} failed.");
    } else {
        blad::diagnostic!("■ {stage} failed ({stats}).");
    }
}

/// Announces that pre-verification (the Rust baseline build) is starting.
pub fn pre_verification_start(command: &str) {
    blad::diagnostic!("▶ Pre-verifying: {command}");
}

/// Announces that pre-verification ended, naming the outcome.
pub fn pre_verification_end(command: &str, success: bool) {
    if success {
        blad::diagnostic!("■ Pre-verification `{command}` passed.");
    } else {
        blad::diagnostic!("■ Pre-verification `{command}` failed.");
    }
}

/// Announces that work is being handed to Skott (the model turn).
pub fn skott_handoff(task_id: &str, role: &str, model: &str) {
    if model.is_empty() {
        blad::diagnostic!("→ Handing `{task_id}` to Skott (role `{role}`)…");
    } else {
        blad::diagnostic!("→ Handing `{task_id}` to Skott (role `{role}`, model `{model}`)…");
    }
}

/// Announces that a Skott handoff has ended, naming the outcome.
pub fn skott_end(task_id: &str, success: bool) {
    if success {
        blad::diagnostic!("← Skott finished `{task_id}`.");
    } else {
        blad::diagnostic!("← Skott stopped on `{task_id}`.");
    }
}

/// Announces that live verification output is now following (or is about to
/// collapse into a summary). Emitted once per stage when the operator can
/// follow along; the captured evidence is unchanged either way.
pub fn live_verification_start(stage: &str) {
    blad::diagnostic!("▶ Live output follows — {stage}");
}

/// Counts `test result:` lines in cargo test output, returning
/// `(passed, failed, ignored)` totals across all harness summaries.
/// Clippy/build stages have no such lines and yield `(0, 0, 0)`.
pub fn test_counts(stdout: &str) -> (usize, usize, usize) {
    let (mut passed, mut failed, mut ignored) = (0usize, 0usize, 0usize);
    for line in stdout.lines() {
        let Some(rest) = line.strip_prefix("test result: ") else {
            continue;
        };
        let scan = |unit: &str| -> usize {
            rest.split([';', '.'])
                .find_map(|part| {
                    part.trim()
                        .strip_suffix(unit)
                        .and_then(|n| n.trim().parse().ok())
                })
                .unwrap_or(0)
        };
        passed += scan(" passed");
        failed += scan(" failed");
        ignored += scan(" ignored");
    }
    (passed, failed, ignored)
}

/// Formats [`test_counts`] as a short stats fragment, or an empty string when
/// the stage reported no test counts (e.g. clippy or build stages).
pub fn test_stats(stdout: &str) -> String {
    let (passed, failed, ignored) = test_counts(stdout);
    if passed == 0 && failed == 0 && ignored == 0 {
        return String::new();
    }
    let mut parts = Vec::new();
    if passed > 0 {
        parts.push(format!("{passed} passed"));
    }
    if failed > 0 {
        parts.push(format!("{failed} failed"));
    }
    if ignored > 0 {
        parts.push(format!("{ignored} ignored"));
    }
    parts.join(", ")
}

/// The verification-stage label used in end lines: the `cargo …` command as
/// printed, with the offline/locked flags stripped so the stage reads as
/// `cargo test` rather than `cargo test --offline --locked`.
pub fn stage_label(command: &str) -> String {
    command
        .split_whitespace()
        .filter(|flag| !matches!(*flag, "--offline" | "--locked"))
        .collect::<Vec<_>>()
        .join(" ")
}

/// The failing test names reported by cargo test output, in order, capped at
/// `limit`. Empty for non-test stages.
pub fn failed_tests(stdout: &str, limit: usize) -> Vec<String> {
    stdout
        .lines()
        .filter_map(|line| {
            line.strip_prefix("test ")
                .and_then(|line| line.strip_suffix(" ... FAILED"))
                .map(str::trim)
                .filter(|name| !name.is_empty())
                .map(str::to_owned)
        })
        .take(limit)
        .collect()
}

/// The first diagnostic line of a failed stage, for the one-line summary.
/// Prefers the first `error:`/`warning:` line, else the first non-empty line.
pub fn first_diagnostic(stdout: &str, stderr: &str) -> Option<String> {
    for text in [stdout, stderr] {
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("error") || trimmed.starts_with("warning") {
                return Some(truncate(trimmed, 180));
            }
        }
    }
    for text in [stdout, stderr] {
        for line in text.lines() {
            let trimmed = line.trim();
            if !trimmed.is_empty()
                && !trimmed.starts_with("Compiling")
                && !trimmed.starts_with("Finished")
            {
                return Some(truncate(trimmed, 180));
            }
        }
    }
    None
}

/// A Markdown summary of one verification stage, for the final report:
/// outcome, stats, failing tests, and a pointer to the retained log when
/// present. The live output itself is retained in the attempt evidence, not
/// replayed here.
pub fn stage_summary_markdown(
    command: &str,
    success: bool,
    stdout: &str,
    stderr: &str,
    retained: Option<&str>,
) -> String {
    let label = stage_label(command);
    let stats = test_stats(stdout);
    let mut text = if success {
        if stats.is_empty() {
            format!("- ✅ **{label}** — passed")
        } else {
            format!("- ✅ **{label}** — passed ({stats})")
        }
    } else {
        let stats_suffix = if stats.is_empty() {
            String::new()
        } else {
            format!(" ({stats})")
        };
        format!("- ❌ **{label}** — failed{stats_suffix}")
    };
    if !success {
        let failed = failed_tests(stdout, 5);
        if !failed.is_empty() {
            let names = failed
                .iter()
                .map(|name| presentation::literal(name))
                .collect::<Vec<_>>()
                .join(", ");
            text.push_str(&format!("\n  - Failing tests: {names}"));
        }
        if let Some(diagnostic) = first_diagnostic(stdout, stderr) {
            text.push_str(&format!(
                "\n  - First diagnostic: {}",
                presentation::literal(&diagnostic)
            ));
        }
    }
    if let Some(retained) = retained
        && !retained.is_empty()
    {
        text.push_str(&format!(
            "\n  - Retained diagnostic: {}",
            presentation::literal(retained)
        ));
    }
    text
}

/// The phase name of the first failed verification stage, or `None` when all
/// stages passed. `stages` is `(command, success)` in execution order.
pub fn first_failed_phase(stages: &[(String, bool)]) -> Option<String> {
    stages
        .iter()
        .find(|(_, success)| !*success)
        .map(|(command, _)| stage_label(command))
}

fn truncate(text: &str, max_chars: usize) -> String {
    crate::bark::truncate(&presentation::sanitize(text), max_chars)
}

// Thread-local collection of Markdown stage summaries for the verification
// pass currently running. Task runs are single-threaded dispatch (each shell
// command is its own process), so a thread-local is sufficient; the
// summaries are presentation only and never affect disposition or evidence.
// `record_stage_summary` pushes, `take_stage_summaries` drains.
thread_local! {
    static STAGE_SUMMARIES: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Records one verification stage's Markdown summary for the final report.
pub fn record_stage_summary(summary: String) {
    STAGE_SUMMARIES.with(|summaries| summaries.borrow_mut().push(summary));
}

/// Drains the recorded verification stage summaries, in execution order.
pub fn take_stage_summaries() -> Vec<String> {
    STAGE_SUMMARIES.with(|summaries| std::mem::take(&mut *summaries.borrow_mut()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn end_line_names_failed_phase_and_uses_success_label() {
        // The builders are exercised through their pure parts here; the
        // diagnostic writes themselves are covered by the run tests.
        assert_eq!(RunOutcome::Failed.label(), "failed");
        assert_eq!(RunOutcome::Success.label(), "success");
        assert!(RunOutcome::Failed.is_failure());
        assert!(!RunOutcome::AwaitingDecision.is_failure());
        assert_eq!(
            first_failed_phase(&[
                (
                    "cargo clippy --offline --locked --all-targets -- -D warnings".into(),
                    true
                ),
                ("cargo build --offline --locked".into(), true),
                ("cargo test --offline --locked".into(), false),
            ]),
            Some("cargo test".into())
        );
        assert_eq!(first_failed_phase(&[("cargo build".into(), true)]), None);
    }

    #[test]
    fn stage_summary_record_round_trips() {
        record_stage_summary("- ✅ **cargo build** — passed".into());
        record_stage_summary("- ❌ **cargo test** — failed (2 failed)".into());
        assert_eq!(
            take_stage_summaries(),
            vec![
                "- ✅ **cargo build** — passed".to_string(),
                "- ❌ **cargo test** — failed (2 failed)".to_string(),
            ]
        );
        assert!(take_stage_summaries().is_empty());
    }

    #[test]
    fn test_counts_sum_harness_summaries() {
        let stdout = "\
test result: ok. 12 passed; 0 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.42s
test result: FAILED. 3 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.10s
";
        assert_eq!(test_counts(stdout), (15, 2, 1));
        assert_eq!(test_stats(stdout), "15 passed, 2 failed, 1 ignored");
        assert_eq!(test_counts("   Compiling kvist v0.1.0"), (0, 0, 0));
        assert_eq!(test_stats("   Compiling kvist v0.1.0"), "");
    }

    #[test]
    fn failed_tests_and_stage_label() {
        let stdout = "\
test kvist::foo::works ... ok
test kvist::foo::breaks ... FAILED
test kvist::bar::also_breaks ... FAILED
";
        assert_eq!(
            failed_tests(stdout, 5),
            vec![
                "kvist::foo::breaks".to_string(),
                "kvist::bar::also_breaks".to_string()
            ]
        );
        assert_eq!(failed_tests(stdout, 1).len(), 1);
        assert_eq!(stage_label("cargo test --offline --locked"), "cargo test");
        assert_eq!(
            stage_label("cargo clippy --offline --locked --all-targets -- -D warnings"),
            "cargo clippy --all-targets -- -D warnings"
        );
    }

    #[test]
    fn stage_summary_markdown_reports_failure_stats() {
        let stdout = "\
test a::one ... FAILED
test result: FAILED. 4 passed; 1 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.1s
";
        let summary = stage_summary_markdown(
            "cargo test --offline --locked",
            false,
            stdout,
            "error: assertion failed",
            Some(".kvist/logs/verify-1.log"),
        );
        assert!(summary.contains("**cargo test**"), "{summary}");
        assert!(summary.contains("4 passed, 1 failed"), "{summary}");
        assert!(summary.contains("a::one"), "{summary}");
        assert!(summary.contains("Retained diagnostic"), "{summary}");
        let ok = stage_summary_markdown("cargo build --offline --locked", true, "", "", None);
        assert_eq!(ok, "- ✅ **cargo build** — passed");
    }

    #[test]
    fn elapsed_formats() {
        assert_eq!(format_elapsed(Duration::from_secs(5)), "5s");
        assert_eq!(format_elapsed(Duration::from_secs(75)), "1m 15s");
        assert_eq!(format_elapsed(Duration::from_secs(3661)), "1h 1m");
    }
}
