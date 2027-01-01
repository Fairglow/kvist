//! Failure classification for verification outcomes.
//!
//! A verification failure is not one thing. Treating every red stage
//! as "the agent's fault, repair it" burned repair rounds on
//! pre-existing breakage, on integration suites a component task
//! cannot influence, and on environment problems no edit can fix.
//! Classification happens before any repair round is spent:
//!
//! - `Introduced` — the failure involves paths inside the attempt's
//!   approved write scope. The agent may repair it.
//! - `PreExisting` — the same failure signature was already recorded
//!   as failing before this attempt's edits. It is not this task's
//!   fault; the attempt is deferred, not repaired.
//! - `External` — every located failure site is outside the approved
//!   write scope. Fix it in the owning component, or hand it to
//!   cross-component repair; do not spend this attempt's rounds.
//! - `Integration` — the failing stage is an integration stage (or a
//!   test stage whose only located sites are integration targets).
//!   Integration results gate integration, not component tasks.
//! - `Environment` — no verdict was obtained, a timeout/output bound
//!   fired, or the diagnostic is an infrastructure failure. No edit
//!   is expected to fix it; report the lane problem instead.
//! - `Intent` — the diagnostic names an intent document or a public
//!   contract. Only a component task (or a scheduled plan) may change
//!   intent; a repair session must not.
//!
//! Classification is conservative: an unlocated or ambiguous failure
//! stays `Introduced` (the attempt's own problem), never silently
//! reclassified as someone else's.

use std::collections::BTreeSet;
use std::path::Path;

use super::repair::FailureSites;
use super::{AttemptWriteScope, VerificationResult};
use crate::sandbox::TaskSource;

/// Where a verification failure belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FailureClass {
    /// Inside the attempt's approved write scope.
    Introduced,
    /// Already failing before this attempt's edits.
    PreExisting,
    /// Located only outside the approved write scope.
    External,
    /// An integration stage, or integration-only sites.
    Integration,
    /// No verdict or an infrastructure failure.
    Environment,
    /// An intent document or public contract is implicated.
    Intent,
}

impl FailureClass {
    /// Whether a repair round may be spent on this class.
    pub(super) fn repairable(self) -> bool {
        matches!(self, Self::Introduced)
    }

    /// Human-readable name, for diagnostics and reports.
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Introduced => "introduced",
            Self::PreExisting => "pre-existing",
            Self::External => "external",
            Self::Integration => "integration",
            Self::Environment => "environment",
            Self::Intent => "intent",
        }
    }
}

/// A stable, content-addressed signature of one verification outcome,
/// used to tell "already failing before this attempt" from "this
/// attempt broke it". It hashes the command, the exit code, and the
/// located failure sites — not the full output, which embeds
/// timestamps and ephemeral paths.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct FailureSignature(String);

impl FailureSignature {
    pub(super) fn of(
        source: &TaskSource<'_>,
        command: &str,
        exit_code: Option<i32>,
        stdout: &str,
        stderr: &str,
    ) -> Self {
        let sites = FailureSites::observe(*source, command, stdout, stderr);
        let mut key = format!("{command}\0{exit_code:?}\0");
        for path in sites.located_paths() {
            key.push_str(&path.display().to_string());
            key.push('\0');
        }
        // When nothing is located, fall back to the first non-empty
        // diagnostic line so identical unlocated failures still match.
        if sites.located_paths().is_empty() {
            key.push_str(
                stderr
                    .lines()
                    .chain(stdout.lines())
                    .map(str::trim)
                    .find(|line| !line.is_empty())
                    .unwrap_or(""),
            );
        }
        Self(super::digest(key.as_bytes()))
    }

    pub(super) fn of_result(source: &TaskSource<'_>, result: &VerificationResult) -> Self {
        Self::of(
            source,
            &result.command,
            result.exit_code,
            &result.stdout,
            &result.stderr,
        )
    }
}

/// Signatures already observed failing before an attempt's edits.
/// Shared across a whole drain (one instance per `task run`), so a
/// failure seen in an earlier component is recognised as pre-existing
/// in a later one instead of being re-diagnosed from scratch.
///
/// Only preflight baselines may seed this set. A verification failure
/// observed *during* an attempt must never be recorded here: the
/// verification loop re-checks after every repair round, and a
/// persistent introduced failure (one the repair round did not fix)
/// would otherwise match its own earlier observation on the next
/// iteration and be misreported as `pre-existing`, spending no
/// further repair rounds on a failure the attempt actually caused.
#[derive(Default)]
pub(super) struct KnownFailures {
    signatures: BTreeSet<FailureSignature>,
}

impl KnownFailures {
    /// Record a failure observed before any inference ran (a preflight
    /// baseline). This is the only way signatures enter the set.
    pub(super) fn record(&mut self, source: &TaskSource<'_>, result: &VerificationResult) {
        if !result.success {
            self.signatures
                .insert(FailureSignature::of_result(source, result));
        }
    }

    pub(super) fn contains(&self, source: &TaskSource<'_>, result: &VerificationResult) -> bool {
        self.signatures
            .contains(&FailureSignature::of_result(source, result))
    }
}

/// Classify one verification failure. `known` carries signatures
/// already failing before this attempt; `stage` is the stage label
/// (`lint`, `build`, `test`, …) so integration stages are named as
/// such even when their diagnostics locate nothing.
pub(super) fn classify(
    source: &TaskSource<'_>,
    stage: Option<&str>,
    result: &VerificationResult,
    write_scope: &[AttemptWriteScope],
    known: &KnownFailures,
) -> FailureClass {
    if result.timed_out || result.output_limit_exceeded || result.process_limit_exceeded {
        return FailureClass::Environment;
    }
    let exit = result.exit_code;
    if !result.success && !matches!(exit, Some(0) | Some(1) | Some(101)) {
        return FailureClass::Environment;
    }
    // A located site naming an intent document is intent; a bare
    // mention of one in captured output is not. `FailureSites`
    // only locates `--> path:line:col` diagnostics and panic
    // locations, so a test whose assertion text mentions
    // "public contract" (or a fixture that prints a document
    // name) must not pre-empt site-based classification. The
    // check runs over the raw diagnostic lines as well as the
    // located paths: `FailureSites` maps only `.rs` locations,
    // so a `--> maerg/CONTRACT.md:12:3` diagnostic would
    // otherwise be unlocated and fall through to Introduced.
    let sites = FailureSites::observe(*source, &result.command, &result.stdout, &result.stderr);
    let located_intent = sites.located_paths().iter().any(|path| {
        path.file_name().is_some_and(|name| {
            matches!(
                name.to_string_lossy().as_ref(),
                "REQUIREMENTS.md" | "CONTRACT.md" | "DESIGN.md" | "ROOT_CONTRACT.md"
            )
        })
    });
    let diagnostic_intent = result
        .stdout
        .lines()
        .chain(result.stderr.lines())
        .any(|line| {
            line.trim_start().starts_with("--> ")
                && [
                    "requirements.md",
                    "contract.md",
                    "design.md",
                    "root_contract.md",
                ]
                .iter()
                .any(|name| line.to_ascii_lowercase().contains(name))
        });
    if located_intent || diagnostic_intent {
        return FailureClass::Intent;
    }
    if known.contains(source, result) {
        return FailureClass::PreExisting;
    }
    let is_integration_stage = stage
        .is_some_and(|stage| stage.contains("integration") || result.command.contains(" --tests"));
    if sites.integration_only(write_scope) {
        return FailureClass::Integration;
    }
    if is_integration_stage && sites.located_paths().is_empty() {
        return FailureClass::Integration;
    }
    if sites.external_only(write_scope, false) {
        return FailureClass::External;
    }
    FailureClass::Introduced
}

/// Whether a diagnostic *line* directly names an intent document
/// as the thing that failed (a located `--> REQUIREMENTS.md:…`
/// diagnostic, or a message stating the document's promise is not
/// honoured). Bare mentions — assertion text quoting a document
/// name, or a test named `…_public_contract_…` — do not count:
/// they are evidence about a test, not about intent. Kept for
/// callers that only have captured text; `classify` prefers
/// located sites.
#[allow(dead_code)]
fn names_intent(text: &str) -> bool {
    text.lines().any(|line| {
        let lower = line.to_ascii_lowercase();
        (lower.contains("requirements.md")
            || lower.contains("contract.md")
            || lower.contains("design.md")
            || lower.contains("root_contract.md"))
            && (lower.contains("promise")
                || lower.contains("not honoured")
                || lower.contains("not honored")
                || lower.contains("violates")
                || lower.contains("stale")
                || line.trim_start().starts_with("-->"))
    })
}

/// Whether a located path is an integration target rather than
/// whitebox unit material: anything under a `tests/` directory.
fn is_integration_path(path: &Path) -> bool {
    path.components()
        .any(|component| component.as_os_str() == "tests")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scope(path: &str) -> Vec<AttemptWriteScope> {
        vec![AttemptWriteScope {
            path: path.to_owned(),
            pre_digest: String::new(),
        }]
    }

    fn result(command: &str, exit: Option<i32>, stdout: &str, stderr: &str) -> VerificationResult {
        VerificationResult {
            command: command.to_owned(),
            exit_code: exit,
            success: exit == Some(0),
            timed_out: false,
            output_limit_exceeded: false,
            process_limit_exceeded: false,
            nested_sandbox: false,
            cancelled: false,
            stdout: stdout.to_owned(),
            stderr: stderr.to_owned(),
            tests_failed: false,
            named_unobserved: Vec::new(),
        }
    }

    #[test]
    fn environment_failures_are_not_repaired() {
        let source = TaskSource {
            project_dir: Path::new("/project"),
            component_dir: Path::new("/project/maerg"),
        };
        let known = KnownFailures::default();
        let mut r = result(
            "cargo test --offline --locked --lib --bins --workspace",
            Some(2),
            "",
            "",
        );
        assert_eq!(
            classify(&source, None, &r, &scope("maerg/src"), &known),
            FailureClass::Environment
        );
        r.timed_out = true;
        assert_eq!(
            classify(&source, None, &r, &scope("maerg/src"), &known),
            FailureClass::Environment
        );
    }

    #[test]
    fn pre_existing_signature_is_recognised() {
        let source = TaskSource {
            project_dir: Path::new("/project"),
            component_dir: Path::new("/project/maerg"),
        };
        let mut known = KnownFailures::default();
        let failing = result(
            "cargo build --offline --locked",
            Some(101),
            "",
            "error: cannot find type `Missing`\n  --> maerg/src/lib.rs:3:5\n",
        );
        known.record(&source, &failing);
        assert_eq!(
            classify(&source, None, &failing, &scope("maerg/src"), &known),
            FailureClass::PreExisting
        );
    }

    #[test]
    fn intent_named_diagnostics_are_not_repaired() {
        let source = TaskSource {
            project_dir: Path::new("/project"),
            component_dir: Path::new("/project/maerg"),
        };
        // A diagnostic located in an intent document itself is intent.
        let r = result(
            "cargo test --offline --locked --lib --bins --workspace",
            Some(101),
            "",
            "error: contract.md promise not honoured by implementation\n  --> maerg/CONTRACT.md:12:3\n",
        );
        assert_eq!(
            classify(
                &source,
                None,
                &r,
                &scope("maerg/src"),
                &KnownFailures::default()
            ),
            FailureClass::Intent
        );
        // A bare mention of a document name in assertion text is not:
        // the failure stays with the attempt's own sites.
        let r = result(
            "cargo test --offline --locked --lib --bins --workspace",
            Some(101),
            "thread 'decision_responses_only_offer_current_approvals' panicked at maerg/../tests/maerg/contract.rs:376:5:\nassertion failed: public contract fixture title edit did not change the queue\n",
            "",
        );
        assert_eq!(
            classify(
                &source,
                None,
                &r,
                &scope("maerg/src"),
                &KnownFailures::default()
            ),
            FailureClass::Introduced
        );
    }

    #[test]
    fn integration_only_sites_are_integration() {
        let source = TaskSource {
            project_dir: Path::new("/project"),
            component_dir: Path::new("/project/maerg"),
        };
        let r = result(
            "cargo test --offline --locked --workspace --test forma",
            Some(101),
            "thread 'workspace_dogfood' panicked at maerg/tests/forma.rs:404:5:\nexpected RFCs\n",
            "",
        );
        // A panic site under tests/ is an integration site even when it
        // is inside the component's own tests/ directory.
        let class = classify(
            &source,
            Some("test (integration only)"),
            &r,
            &scope("maerg/src"),
            &KnownFailures::default(),
        );
        assert_eq!(class, FailureClass::Integration);
    }

    #[test]
    fn compile_error_in_attempts_own_test_file_is_introduced() {
        // Regression: the 2026-12-23 run blocked
        // `detached-contract-fixture-retry` because a borrow error in
        // the attempt's own newly added regression test
        // (`tests/maerg/detached_task_shelves.rs:681`) was classified
        // `integration` and no repair model was dispatched. The site
        // is inside the contract-test attempt's write scope (the
        // suite directory), so it is this attempt's fault.
        let source = TaskSource {
            project_dir: Path::new("/project"),
            component_dir: Path::new("/project/maerg"),
        };
        let r = result(
            "cargo clippy --offline --locked --all-targets -- -D warnings",
            Some(101),
            "",
            "error[E0716]: temporary value dropped while borrowed\n  --> /rust/project/tests/maerg/detached_task_shelves.rs:681:27\n",
        );
        assert_eq!(
            classify(
                &source,
                Some("clippy"),
                &r,
                &scope("tests/maerg"),
                &KnownFailures::default()
            ),
            FailureClass::Introduced
        );
        // The same diagnostic outside the attempt's write scope (a
        // different component's suite) is still integration.
        assert_eq!(
            classify(
                &source,
                Some("clippy"),
                &r,
                &scope("tests/other"),
                &KnownFailures::default()
            ),
            FailureClass::Integration
        );
    }

    #[test]
    fn integration_path_predicate() {
        assert!(is_integration_path(Path::new("maerg/tests/forma.rs")));
        assert!(is_integration_path(Path::new("tests/maerg/contract.rs")));
        assert!(!is_integration_path(Path::new("maerg/src/lib.rs")));
    }

    #[test]
    fn attempt_observed_failures_do_not_become_pre_existing() {
        // Regression: the 2026-12-24 overnight run classified two
        // attempt-introduced failures as `pre-existing` and spent no
        // further repair rounds on them. The verification loop used
        // to record every failed verification into `KnownFailures`,
        // so a failure that survived one repair round matched its
        // own earlier observation on the next iteration. Only
        // preflight baselines seed the set now; an unseeded failure
        // stays `Introduced` no matter how often it is re-observed.
        let source = TaskSource {
            project_dir: Path::new("/project"),
            component_dir: Path::new("/project/maerg"),
        };
        let failing = result(
            "cargo clippy --offline --locked --all-targets -- -D warnings",
            Some(101),
            "",
            "error[E0277]: `BTreeSet<u64>` doesn't implement `Display`\n  --> tests/maerg/contract.rs:393:61\n",
        );
        let known = KnownFailures::default();
        for _ in 0..3 {
            assert_eq!(
                classify(
                    &source,
                    Some("clippy"),
                    &failing,
                    &scope("tests/maerg"),
                    &known
                ),
                FailureClass::Introduced,
                "an attempt-observed failure must stay Introduced"
            );
        }
        // Seeding the same signature as a preflight baseline (before
        // any inference) still recognises it as pre-existing.
        let mut seeded = KnownFailures::default();
        seeded.record(&source, &failing);
        assert_eq!(
            classify(
                &source,
                Some("clippy"),
                &failing,
                &scope("tests/maerg"),
                &seeded
            ),
            FailureClass::PreExisting
        );
    }

    #[test]
    fn formatting_failure_is_never_a_blocking_class() {
        // `cargo fmt --check` is enforced by running `cargo fmt`,
        // never by reporting it. Its diffs name only Rust sources,
        // so classification must not turn a formatting-only failure
        // into a `PreExisting`/`External` block before the
        // mechanical fixer has its turn; it stays `Introduced` and
        // the caller repairs it without a model.
        let source = TaskSource {
            project_dir: Path::new("/project"),
            component_dir: Path::new("/project/skott"),
        };
        let known = KnownFailures::default();
        let formatted = result(
            "cargo fmt --check",
            Some(1),
            "Diff in /rust/project/tests/skott/contract.rs:1270:\n     let master = unsafe {\n-        fs::File::from_raw_fd(dup(pty.master.as_fd()).unwrap().into_raw_fd())\n+        fs::File::from_raw_fd(dup(pty.master.as_fd()).unwrap().into_raw_fd())\n     };\n",
            "",
        );
        assert_eq!(
            classify(&source, None, &formatted, &scope("tests/skott"), &known),
            FailureClass::Introduced,
            "a formatting-only failure must be repairable, not blocked"
        );
    }
}
