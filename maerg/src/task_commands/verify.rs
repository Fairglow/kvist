//! `kvist verify`: one whole-project quality check, and with `--fix`
//! a repair run that keeps going until the workspace is green.
//!
//! This is an *operation*, not a queue. Per-component `TODOS.yaml`
//! queues remain the reviewed, revision-bound authority; nothing here
//! rewrites a queue, moves a task, or grants an authoring session. The
//! check runs format, lint, build and tests for every workspace member
//! in a single projection, so a fix that satisfies one component cannot
//! silently break another without being seen.
//!
//! `--fix` is a loop, not a one-shot pass: the stages run in order
//! (format, lint, build, test), and every red stage is fixed and
//! rechecked before the next stage runs. The mechanical fixers are
//! `cargo fmt` and one package-scoped `cargo clippy --fix` per
//! runnable member, in staged, digest-pinned passes over each
//! member's `src/` and `tests/` (the candidate bounds in
//! `sandbox::quality` are sized for a whole workspace, not a single
//! component). A stage that is still red after its mechanical fixers
//! gets a bounded cross-component repair session — whole-workspace
//! source and test write access, intent read-only — and the stage is
//! rechecked; repair repeats, with fresh evidence, until the stage is
//! green or a bounded number of attempts is exhausted. Every failure
//! is just another cause to start (or continue) a repair run; no
//! failure aborts the run before the remaining stages have had their
//! turn, and no failure is reported as fixed until a recheck proves
//! it green.
//!
//! When `--fix` leaves the tree changed and every stage is green, the
//! fixes are committed in parts — one commit per component and kind
//! (format, lint, build, test) — unless `task_run.commit` is
//! `manual`. A red run commits nothing: a partial fix is left as
//! uncommitted work for the operator, never as a commit claiming
//! success. The reserved `tests/<member>/` blackbox external suites
//! at the project root are read-only for the check stages and are
//! never mechanical-fixer roots, even though a member's `[[test]]`
//! path reaches them through a relative `../tests/<member>/`
//! declaration; only the root's own `src/` and `tests/` count when
//! the root manifest itself is a package. Edits are published only
//! for `.rs` files that already existed and still match the digest
//! the fixer observed. A fixer that changed nothing still leaves the
//! next fixer to try; a fixer that could not run is reported with its
//! reason instead of being mistaken for a no-op. Intent documents
//! (`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`,
//! `Cargo.toml`) are never staged, never mounted writable and never
//! published here; a failure that can only be fixed by changing intent
//! is a component-level task, not a project-wide fix.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use super::{
    TaskContext, checked_execution_approval, cross_component, quality_fix, read_queue,
    task_verification_policy, workspace_run_components,
};
use crate::{
    KvistError, Result, config::ProjectConfig, context, sandbox::TaskSource, task_queue::TaskStatus,
};

/// The four stages, in the order a user experiences them: format
/// first (cheapest, and clippy's `--fix` output is the most likely
/// to require reformatting), then lint, then build, then tests.
const STAGES: [&str; 4] = ["format", "lint", "build", "test"];

/// What one `--fix` run may do, beyond checking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct VerifyOptions {
    /// Run the mechanical fixers (`cargo fmt`, per-member
    /// `cargo clippy --fix`) and recheck each stage.
    pub(crate) fix: bool,
    /// After the mechanical fixers, run bounded cross-component
    /// repair sessions for stages that are still red, rechecking
    /// after each one. Implies `fix`.
    pub(crate) cross_component: bool,
    /// Commit the fixes when the run ends green. Honoured only
    /// together with `fix`; a red run never commits. Respects
    /// `task_run.commit = "manual"` in `kvist.toml`.
    pub(crate) commit: bool,
}

impl VerifyOptions {
    /// Whether any fixing (mechanical or model-backed) is allowed.
    fn fixing(self) -> bool {
        self.fix || self.cross_component
    }
}

/// Which tests the `test` stage runs, selectable with `--tests`.
///
/// Unit tests are the `#[cfg(test)]` modules inside a component's
/// `src/` — whitebox, in-crate. Integration tests are the
/// integration-target files: `tests/` inside a component, plus the
/// external `tests/<member>/` blackbox suites kept outside their
/// components. `Both` (the default) runs each exactly once, in a
/// single Cargo invocation, so a green run is evidence about both
/// kinds; a single-kind run is evidence only about that kind.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub(crate) enum TestSelection {
    /// Unit tests only.
    UnitOnly,
    /// Integration tests only.
    IntegrationOnly,
    /// Unit and integration tests (the default).
    #[default]
    Both,
}

impl TestSelection {
    fn workspace(self) -> crate::sandbox::WorkspaceTestSelection {
        match self {
            Self::UnitOnly => crate::sandbox::WorkspaceTestSelection::UnitOnly,
            Self::IntegrationOnly => crate::sandbox::WorkspaceTestSelection::IntegrationOnly,
            Self::Both => crate::sandbox::WorkspaceTestSelection::Both,
        }
    }

    /// The `test` stage name as reported, so a run's report says which
    /// selection it actually exercised.
    fn stage_label(self) -> &'static str {
        match self {
            Self::UnitOnly => "test (unit only)",
            Self::IntegrationOnly => "test (integration only)",
            Self::Both => "test (unit and integration)",
        }
    }
}

/// Maximum mechanical fixer passes per stage. A fixer that makes no
/// progress must not loop forever.
const MAX_FIX_ROUNDS: usize = 3;

/// Maximum cross-component repair attempts per stage. Each attempt
/// re-gathers evidence from the stage's current diagnostics, so a
/// second attempt sees what the first one changed; a stage that is
/// still red after this many attempts is reported red, not looped
/// on forever.
const MAX_REPAIR_ATTEMPTS: usize = 3;

/// Outcome of one stage after optional fixing and a bounded number of
/// fix-and-recheck rounds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StageOutcome {
    /// Stage name (`lint`, `build`, or `test`).
    pub(crate) stage: &'static str,
    /// Whether the stage is green after fixing.
    pub(crate) passed: bool,
    /// Whether the verdict came from the durable cache instead of a run.
    pub(crate) cached: bool,
    /// Fix passes applied to this stage (0 means the stage passed as-is).
    pub(crate) fixes_applied: usize,
    /// Source paths changed by the fixer, project-relative.
    pub(crate) changed: Vec<String>,
    /// Bounded diagnostic excerpt for a failing stage.
    pub(crate) detail: String,
}

impl StageOutcome {
    fn green(
        stage: &'static str,
        cached: bool,
        fixes_applied: usize,
        changed: Vec<String>,
    ) -> Self {
        Self {
            stage,
            passed: true,
            cached,
            fixes_applied,
            changed,
            detail: String::new(),
        }
    }

    fn failed(
        stage: &'static str,
        fixes_applied: usize,
        changed: Vec<String>,
        detail: String,
    ) -> Self {
        Self {
            stage,
            passed: false,
            cached: false,
            fixes_applied,
            changed,
            detail,
        }
    }
}

/// Project-wide verification report for `kvist verify`.
#[derive(Debug, Clone)]
pub(crate) struct VerifyReport {
    /// Project directory the check ran against.
    pub(crate) project_dir: PathBuf,
    /// Whether `--fix` was requested.
    pub(crate) fix: bool,
    /// Which tests the `test` stage ran.
    pub(crate) tests: TestSelection,
    /// Stage outcomes, in STAGES order.
    pub(crate) stages: Vec<StageOutcome>,
    /// Completed tasks in components whose inputs are unchanged since
    /// this check ran green. They need no further work and are the
    /// tasks to expedite first. Only counted when every stage passes;
    /// otherwise the count is zero, because a red run proves nothing
    /// about any task.
    pub(crate) validated_without_change: usize,
    /// Human guidance when anything failed.
    pub(crate) guidance: String,
    /// Identity of the running `kvist` binary (`path` plus a short
    /// digest of its bytes), recorded so a stale install is visible
    /// in the report rather than masquerading as a source failure.
    pub(crate) binary_identity: String,
    /// Whether cross-component repair was requested.
    pub(crate) cross_component: bool,
    /// Outcome of the cross-component repair sessions, when any ran.
    pub(crate) repair: Option<String>,
    /// Whether `--commit` was requested.
    pub(crate) commit_requested: bool,
    /// Commits created by this run, in creation order (subject and
    /// commit id). Empty when the run was not green, when no fix
    /// changed anything, or when `task_run.commit` is `manual`.
    pub(crate) commits: Vec<CommitRecord>,
}

/// One commit created by a green `--fix --commit` run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CommitRecord {
    /// The commit subject line.
    pub(crate) subject: String,
    /// The full commit id.
    pub(crate) id: String,
    /// Project-relative paths included in the commit.
    pub(crate) paths: Vec<String>,
}

impl VerifyReport {
    /// The command succeeds only when every stage is green.
    pub(crate) fn green(&self) -> bool {
        self.stages.iter().all(|stage| stage.passed)
    }

    /// Stable JSON form used by `--json`.
    pub(crate) fn to_json(&self) -> serde_json::Value {
        json!({
            "status": if self.green() { "success" } else { "error" },
            "command": "verify",
            "project_dir": self.project_dir.to_string_lossy(),
            "fix": self.fix,
            "tests": self.tests.stage_label(),
            "binary": self.binary_identity,
            "cross_component": self.cross_component,
            "repair": self.repair,
            "commit_requested": self.commit_requested,
            "commits": self.commits.iter().map(|commit| json!({
                "subject": commit.subject,
                "id": commit.id,
                "paths": commit.paths,
            })).collect::<Vec<_>>(),
            "green": self.green(),
            "validated_without_change": self.validated_without_change,
            "stages": self.stages.iter().map(|stage| json!({
                "stage": stage.stage,
                "passed": stage.passed,
                "cached": stage.cached,
                "fixes_applied": stage.fixes_applied,
                "changed": stage.changed,
                "detail": stage.detail,
            })).collect::<Vec<_>>(),
            "guidance": self.guidance,
        })
    }
}

/// Run the whole-project verification. With `fix`, run the
/// mechanical fixers (`cargo fmt`, then one package-scoped
/// `cargo clippy --fix` per member) and recheck each stage before
/// moving on; never schedule model work. With `cross_component`,
/// a stage that is still red after its mechanical fixers gets
/// bounded cross-component repair sessions (whole-workspace source
/// and test write access, intent read-only), each followed by a
/// recheck with fresh evidence, until the stage is green or the
/// attempt bound is exhausted. Repair is for restoring green
/// against existing intent; a fix that needs intent, a public API,
/// or a dependency is escalated and scheduled as a component task
/// instead. With `commit`, a green run commits its fixes in parts
/// (one commit per component and kind), unless
/// `task_run.commit` is `manual`.
pub(crate) fn run(
    project: &context::ProjectContext,
    options: VerifyOptions,
    tests: TestSelection,
) -> Result<VerifyReport> {
    run_with_options(project, options, tests)
}

/// One bounded cross-component repair session for a task whose
/// verification failed only outside its write scope, then a whole-
/// workspace re-verification. This is the task-run trigger for the
/// repair worker: the per-task repair loop refuses to guess outside
/// its scope, so the failure is handed to the one authority that may
/// edit across components (intent read-only, anti-weakening guards,
/// digest-pinned publication).
///
/// Returns a human-readable outcome for the task's deferral record.
/// `Unavailable`/`Escalated` leave the task deferred exactly as
/// before; `Published` re-verifies, and the caller still defers the
/// task (its own verification must pass on its own terms) but now
/// with the repair result recorded. Never panics, never blocks the
/// drain: any error is reported as a string.
pub(crate) fn repair_for_external_failure(
    project_dir: &Path,
    config: &ProjectConfig,
    command: &str,
) -> String {
    if !config.task_run.cross_component_repair {
        return "cross-component repair is disabled (`task_run.cross_component_repair = false`); no session was dispatched".to_owned();
    }
    let project = context::ProjectContext {
        project_dir: project_dir.to_path_buf(),
    };
    let Ok(report) = run_with_options(
        &project,
        VerifyOptions {
            fix: true,
            cross_component: true,
            commit: false,
        },
        TestSelection::Both,
    ) else {
        return "cross-component repair could not run whole-workspace verification; no session was dispatched".to_owned();
    };
    match report.repair.as_deref() {
        Some(repair) => format!(
            "cross-component repair attempted for the external failure of `{command}`: {repair}"
        ),
        None if report.green() => format!(
            "whole-workspace verification is green after the external failure of `{command}`; no repair was needed"
        ),
        None => format!(
            "cross-component repair did not run for the external failure of `{command}`; the failing stage remains for a human or a component task"
        ),
    }
}

pub(crate) fn run_with_options(
    project: &context::ProjectContext,
    options: VerifyOptions,
    tests: TestSelection,
) -> Result<VerifyReport> {
    let fix = options.fixing();
    let cross_component = options.cross_component;
    // Normalize once, to a canonical absolute path, before anything
    // derives a child from it: `ProjectContext::resolve` joins an
    // explicit argument onto the current directory without resolving
    // it, so `kvist verify --fix ../kvist` would otherwise feed
    // `..`-bearing paths into the projection, the fixer roots and
    // publication. Only relative manifest declarations (for example a
    // `[[test]] path = "../tests/<member>/contract.rs"` registration)
    // may contain `..`; every path this command constructs is absolute
    // and normalized. A nonexistent root then fails here, as it would
    // have at `config::load` anyway.
    let project_dir = project
        .project_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "resolve project root",
            path: project.project_dir.clone(),
            source,
        })?;
    let config = crate::config::load(&project_dir)?;
    let policy = task_verification_policy(&config)?.clone();
    let timeout = Duration::from_secs(policy.timeout_seconds);
    let output_limit = policy.max_output_bytes;

    if !is_rust_project(&project_dir) {
        return Err(KvistError::SandboxUnavailable {
            runner: config
                .sandbox
                .as_ref()
                .map_or_else(|| "<unconfigured>".to_owned(), |value| value.runner.clone()),
            reason: "`kvist verify` requires a Rust workspace (a `Cargo.toml` at the project root)"
                .to_owned(),
        });
    }
    let contexts = workspace_run_components(&project_dir)?;
    if contexts.is_empty() {
        return Err(KvistError::SandboxUnavailable {
            runner: config
                .sandbox
                .as_ref()
                .map_or_else(|| "<unconfigured>".to_owned(), |value| value.runner.clone()),
            reason: "no runnable components were discovered; run `kvist doctor`".to_owned(),
        });
    }

    // Tooling freshness: the execution approval already binds the
    // sandbox runner's identity, so a stale `galla` fails approval
    // (and says so). Nothing bound the running `kvist` binary
    // itself, so a stale `kvist` could issue argv shapes the runner
    // never approved and report only "no verdict". Record the
    // running binary's identity in the report so a stale install is
    // visible in the output instead of masquerading as a source
    // failure.
    let binary_identity = running_binary_identity();
    let (approval, runner) = checked_execution_approval(&project_dir, &config)?;
    let sandbox_config =
        config
            .sandbox
            .as_ref()
            .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
                reason: "sandbox configuration is absent".to_owned(),
            })?;
    let probe = crate::sandbox::ensure_available(
        sandbox_config,
        &project_dir,
        config.vcs,
        &runner,
        &approval.backend(),
    )?;
    let admission = crate::vendor_command::ProtectedCargoAdmission {
        vcs: config.vcs,
        runner: &runner,
        backend: &probe.backend,
        policy_identity: &approval.approval_digest,
    };

    let mut cache = crate::sandbox::RustBaselineCache::default();
    let source = TaskSource {
        project_dir: &project_dir,
        component_dir: &project_dir,
    };
    let cancellation = sav::CancellationToken::new();

    // Stages run in order, and each stage is fully repaired
    // (mechanical fixers, then cross-component repair sessions)
    // before the next stage starts: a stage that is still red after
    // its fixers is rechecked with fresh evidence until it is green
    // or the attempt bounds are exhausted, and only then does the
    // run move on. A red stage never aborts the run — the remaining
    // stages still run, so the report shows every failure, and the
    // next `verify --fix` starts from the first red stage again.
    // Cross-component repair never edits intent; an escalation is
    // scheduled as a component task instead.
    let mut stages: Vec<StageOutcome> = Vec::new();
    let mut repair_notes: Vec<String> = Vec::new();
    for stage in STAGES {
        // The report names the test selection on the `test` stage;
        // the other stages keep their bare names.
        let report_stage = if stage == "test" {
            tests.stage_label()
        } else {
            stage
        };
        // Formatting is enforced, not merely checked: a red
        // `format` stage runs `cargo fmt` and rechecks even without
        // `--fix`. Formatting is behaviour-preserving, so leaving it
        // check-only would let an unformatted tree report red forever
        // with no mechanical remedy. Every other stage still needs
        // `--fix` to run its fixers.
        let outcome_fix = fix || stage == "format";
        let mut outcome = run_stage(
            &config,
            &project_dir,
            &admission,
            report_stage,
            tests,
            timeout,
            output_limit,
            &mut cache,
            source,
            &cancellation,
            outcome_fix,
            &contexts,
        )?;
        if cross_component && fix && !outcome.passed {
            let mut attempts = 0usize;
            while !outcome.passed && attempts < MAX_REPAIR_ATTEMPTS {
                attempts += 1;
                // A repair session that cannot run (transport,
                // deadline, workspace discovery) must not abort the
                // verify report: the stage outcomes are the primary
                // evidence. Report the failure as `Unavailable` and
                // keep the report.
                let repair_outcome = match cross_component::session::repair_stage(
                    &project_dir,
                    stage,
                    &outcome.detail,
                ) {
                    Ok(outcome) => outcome,
                    Err(error) => cross_component::session::RepairOutcome::Unavailable(format!(
                        "repair session could not run: {error}"
                    )),
                };
                match repair_outcome {
                    cross_component::session::RepairOutcome::Published(edits) => {
                        // Retain a recoverable record of exactly what
                        // was published (paths, preimage digests, new
                        // contents) before re-verifying: if the
                        // recheck is still red, the operator must be
                        // able to revert precisely these edits, not
                        // guess. The record lives under
                        // `.kvist/repair/` (ignored state, never
                        // intent).
                        let record = serde_json::json!({
                            "schema_version": 1,
                            "stage": stage,
                            "attempt": attempts,
                            "published_at": std::time::SystemTime::now()
                                .duration_since(std::time::UNIX_EPOCH)
                                .map(|value| value.as_secs())
                                .unwrap_or(0),
                            "edits": edits.iter().map(|edit| json!({
                                "path": edit.relative_path.to_string_lossy(),
                                "original_digest": format!("sha256:{}", edit.original_digest),
                                "contents": edit.contents,
                            })).collect::<Vec<_>>(),
                        });
                        let repair_dir = project_dir.join(".kvist").join("repair");
                        let _ = std::fs::create_dir_all(&repair_dir);
                        let _ = std::fs::write(
                            repair_dir.join(format!("{stage}-attempt-{attempts}.json")),
                            serde_json::to_string_pretty(&record).unwrap_or_default(),
                        );
                        let changed: Vec<String> = edits
                            .iter()
                            .map(|edit| edit.relative_path.to_string_lossy().into_owned())
                            .collect();
                        let recheck = run_stage(
                            &config,
                            &project_dir,
                            &admission,
                            report_stage,
                            tests,
                            timeout,
                            output_limit,
                            &mut cache,
                            source,
                            &cancellation,
                            fix,
                            &contexts,
                        )?;
                        let passed = recheck.passed;
                        let mut merged = recheck;
                        merged.fixes_applied = outcome.fixes_applied + 1;
                        for path in outcome.changed.into_iter().chain(changed) {
                            if !merged.changed.contains(&path) {
                                merged.changed.push(path);
                            }
                        }
                        outcome = merged;
                        repair_notes.push(if passed {
                            format!(
                                "Cross-component repair attempt {attempts} for `{stage}` published {} file(s) and the stage is green after re-verification.",
                                edits.len()
                            )
                        } else {
                            format!(
                                "Cross-component repair attempt {attempts} for `{stage}` published {} file(s) but the stage is still red after re-verification; the exact published edits are retained at `.kvist/repair/{stage}-attempt-{attempts}.json` for explicit recovery.",
                                edits.len()
                            )
                        });
                    }
                    cross_component::session::RepairOutcome::Escalated(escalation) => {
                        let hint = escalation.scheduling_hint();
                        match cross_component::session::stage_escalation(
                            &project_dir,
                            &escalation,
                        ) {
                            Ok(Some(plan_id)) => repair_notes.push(format!(
                                "Cross-component repair escalated for `{stage}` and staged plan `{plan_id}` on the owning component. {hint}"
                            )),
                            Ok(None) => repair_notes.push(format!(
                                "Cross-component repair escalated for `{stage}` without staging a plan (no owning component or no model). {hint}"
                            )),
                            Err(error) => repair_notes.push(format!(
                                "Cross-component repair escalated for `{stage}` but staging the plan failed: {error}. {hint}"
                            )),
                        }
                        break;
                    }
                    cross_component::session::RepairOutcome::Unavailable(reason) => {
                        repair_notes.push(format!(
                            "Cross-component repair attempt {attempts} did not run for `{stage}`: {reason}."
                        ));
                        break;
                    }
                }
            }
        }
        stages.push(outcome);
    }

    // Only a fully green run is evidence about tasks. A stage that was
    // cached is itself proof that its tracked inputs are unchanged
    // since the last green check; a stage that just ran green proves
    // the current inputs. Either way, completed tasks in components
    // whose inputs did not change need no further work.
    let green = stages.iter().all(|stage| stage.passed);
    let validated_without_change = if green {
        count_completed_tasks(&contexts)
    } else {
        0
    };

    // Commit only a green run's fixes, in parts, and only when the
    // caller asked for it and the project does not use a manual
    // commit policy. A red run leaves its partial fixes uncommitted:
    // never commit a tree that has not been proven green.
    let mut commits: Vec<CommitRecord> = Vec::new();
    if green && options.commit && options.fixing() {
        match commit_fixes(&project_dir, &config, &contexts, &stages) {
            Ok(created) => commits = created,
            Err(error) => {
                // The stages are green and the fixes are published;
                // a commit failure must not turn a green run red,
                // but it must be visible. Record it in the repair
                // notes so the report says exactly what happened.
                repair_notes.push(format!(
                    "Verification is green, but committing the fixes failed: {error}. The fixes are left uncommitted in the working tree."
                ));
            }
        }
    }
    let repair_report = if repair_notes.is_empty() {
        None
    } else {
        Some(repair_notes.join("\n"))
    };

    let guidance = if green {
        String::new()
    } else {
        let failed: Vec<&'static str> = stages
            .iter()
            .filter(|stage| !stage.passed)
            .map(|stage| stage.stage)
            .collect();
        format!(
            "Workspace verification failed at: {}. Run `kvist verify --fix` again: every failure starts a repair run, and each stage is fixed and rechecked before the next one runs. Do not start new development on top of a red workspace; the failing stage is the next work. A failure that can only be fixed by changing intent (REQUIREMENTS.md, CONTRACT.md, DESIGN.md) needs a component task, not a project-wide fix.",
            failed.join(", ")
        )
    };

    Ok(VerifyReport {
        project_dir,
        fix,
        tests,
        stages,
        validated_without_change,
        guidance,
        binary_identity,
        cross_component,
        repair: repair_report,
        commit_requested: options.commit,
        commits,
    })
}

/// `path (sha256:<first 16 hex>)` for the running binary, or
/// `unknown` when it cannot be resolved or read. Best-effort only:
/// a failure here must never block verification.
fn running_binary_identity() -> String {
    let Ok(exe) = std::env::current_exe() else {
        return "unknown".to_owned();
    };
    match std::fs::read(&exe) {
        Ok(bytes) => {
            use sha2::Digest;
            let digest = hex::encode(sha2::Sha256::digest(&bytes));
            format!("{} (sha256:{})", exe.display(), &digest[..16])
        }
        Err(_) => format!("{} (unreadable)", exe.display()),
    }
}

fn is_rust_project(project_dir: &Path) -> bool {
    project_dir.join("Cargo.toml").is_file()
}

/// Group the changed paths of a green `--fix` run into commits, one
/// per component and kind (format, lint, build, test), in stage
/// order. A path changed by several stages is grouped under the
/// first stage that changed it, so each path is committed exactly
/// once. Paths whose component cannot be determined (for example a
/// root-package file when the root is not a discovered component)
/// group under the project root.
fn commit_groups(
    contexts: &[TaskContext],
    stages: &[StageOutcome],
) -> Vec<(String, &'static str, Vec<String>)> {
    let mut groups: Vec<(String, &'static str, Vec<String>)> = Vec::new();
    let mut assigned: BTreeSet<String> = BTreeSet::new();
    for stage in stages {
        if stage.changed.is_empty() {
            continue;
        }
        let mut by_component: Vec<(String, Vec<String>)> = Vec::new();
        for path in &stage.changed {
            if !assigned.insert(path.clone()) {
                continue;
            }
            let component = component_of_path(contexts, path);
            if let Some(group) = by_component.iter_mut().find(|(name, _)| *name == component) {
                group.1.push(path.clone());
            } else {
                by_component.push((component, vec![path.clone()]));
            }
        }
        for (component, paths) in by_component {
            groups.push((component, stage.stage, paths));
        }
    }
    groups
}

/// The component a project-relative path belongs to: the longest
/// discovered component prefix, or the project root (`.`).
fn component_of_path(contexts: &[TaskContext], path: &str) -> String {
    let mut best: Option<(usize, String)> = None;
    for context in contexts {
        let relative = context.component_path.to_string_lossy();
        if relative.is_empty() || relative == "." {
            continue;
        }
        if path == relative.as_ref()
            || path
                .strip_prefix(relative.as_ref())
                .is_some_and(|rest| rest.starts_with('/'))
        {
            let depth = relative.matches('/').count();
            if best.as_ref().is_none_or(|(seen, _)| depth > *seen) {
                best = Some((depth, relative.into_owned()));
            }
        }
    }
    best.map(|(_, name)| name).unwrap_or_else(|| ".".to_owned())
}

/// Commit the fixes of a green `--fix` run in parts: one commit per
/// component and kind. Each commit is built from an isolated index
/// seeded from HEAD, contains only the paths this run changed, and
/// is published only if HEAD has not moved and the working tree
/// still holds exactly the verified bytes for those paths. Any
/// pre-existing dirty change outside this run's paths is left
/// untouched; a dirty change *inside* a path this run changed
/// refuses the commit, because the bytes on disk are then not the
/// bytes that were verified. `task_run.commit = "manual"` leaves
/// everything uncommitted.
fn commit_fixes(
    project_dir: &Path,
    config: &ProjectConfig,
    contexts: &[TaskContext],
    stages: &[StageOutcome],
) -> Result<Vec<CommitRecord>> {
    use crate::config::CommitFrequency;
    if config.task_run.commit == CommitFrequency::Manual {
        return Ok(Vec::new());
    }
    if config.vcs != crate::config::VcsSelection::Git {
        return Err(KvistError::VcsCommitFailed {
            reason: "verify --commit requires a Git repository".to_owned(),
        });
    }
    let groups = commit_groups(contexts, stages);
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    let mut created = Vec::new();
    for (component, kind, paths) in groups {
        let subject = format!("fix({component}): {kind} verification fixes");
        let id = commit_group(project_dir, &subject, &paths)?;
        created.push(CommitRecord { subject, id, paths });
    }
    Ok(created)
}

fn git_output(project_dir: &Path, args: &[&str], index: Option<&Path>) -> Result<String> {
    let mut command = std::process::Command::new("git");
    command
        .args(["-c", "core.hooksPath=/dev/null"])
        .args(args)
        .current_dir(project_dir)
        .env("LC_ALL", "C")
        .env("LANG", "C");
    if let Some(index) = index {
        command.env("GIT_INDEX_FILE", index);
    }
    let output = command.output().map_err(|source| KvistError::Io {
        operation: "execute git for verify commit",
        path: PathBuf::from("git"),
        source,
    })?;
    if output.status.success() {
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_owned())
    } else {
        Err(KvistError::VcsCommitFailed {
            reason: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        })
    }
}

fn commit_group(project_dir: &Path, subject: &str, paths: &[String]) -> Result<String> {
    let branch = git_output(project_dir, &["symbolic-ref", "HEAD"], None)?;
    if branch.is_empty() {
        return Err(KvistError::VcsCommitFailed {
            reason: "detached HEAD: verify --commit needs a branch".to_owned(),
        });
    }
    let head = git_output(project_dir, &["rev-parse", "HEAD"], None)?;
    // Refuse if any path this run changed is dirty in a way this
    // run did not cause: the staged or unstaged state must agree
    // with the index, and the file on disk must match the bytes
    // that were verified. A path already committed at HEAD (no
    // diff) is skipped rather than committed as a no-op.
    let mut pending: Vec<String> = Vec::new();
    for path in paths {
        let staged = git_output(
            project_dir,
            &["diff", "--cached", "--quiet", "--", path],
            None,
        );
        if staged.is_err() {
            return Err(KvistError::VcsCommitFailed {
                reason: format!(
                    "`{path}` has staged changes this run did not make; refusing to commit over them"
                ),
            });
        }
        let dirty = git_output(project_dir, &["diff", "--quiet", "--", path], None);
        if dirty.is_ok() {
            continue;
        }
        pending.push(path.clone());
    }
    if pending.is_empty() {
        return Err(KvistError::VcsCommitFailed {
            reason: "no changed paths remain to commit".to_owned(),
        });
    }
    let index = std::env::temp_dir().join(format!(
        "kvist-verify-index-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_nanos())
            .unwrap_or(0)
    ));
    let result = (|| -> Result<String> {
        git_output(project_dir, &["read-tree", &head], Some(&index))?;
        for path in &pending {
            git_output(project_dir, &["add", "--", path], Some(&index))?;
        }
        let tree = git_output(project_dir, &["write-tree"], Some(&index))?;
        let current_head = git_output(project_dir, &["rev-parse", "HEAD"], None)?;
        if current_head != head {
            return Err(KvistError::VcsCommitFailed {
                reason: "HEAD moved while committing verify fixes".to_owned(),
            });
        }
        let mut command = std::process::Command::new("git");
        command
            .args([
                "-c",
                "core.hooksPath=/dev/null",
                "commit-tree",
                &tree,
                "-p",
                &head,
            ])
            .current_dir(project_dir)
            .env("LC_ALL", "C")
            .env("LANG", "C")
            .env("GIT_INDEX_FILE", &index)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let mut child = command.spawn().map_err(|source| KvistError::Io {
            operation: "git commit-tree for verify commit",
            path: PathBuf::from("git"),
            source,
        })?;
        {
            use std::io::Write as _;
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| KvistError::VcsCommitFailed {
                    reason: "git commit-tree stdin unavailable".to_owned(),
                })?;
            stdin
                .write_all(format!("{subject}\n").as_bytes())
                .map_err(|source| KvistError::Io {
                    operation: "write commit message for verify commit",
                    path: PathBuf::from("git"),
                    source,
                })?;
        }
        let output = child.wait_with_output().map_err(|source| KvistError::Io {
            operation: "git commit-tree for verify commit",
            path: PathBuf::from("git"),
            source,
        })?;
        if !output.status.success() {
            return Err(KvistError::VcsCommitFailed {
                reason: String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            });
        }
        let commit_id = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        git_output(
            project_dir,
            &["update-ref", &branch, &commit_id, &head],
            None,
        )?;
        Ok(commit_id)
    })();
    let _ = std::fs::remove_file(&index);
    result
}

fn count_completed_tasks(contexts: &[TaskContext]) -> usize {
    contexts
        .iter()
        .filter_map(|context| read_queue(&context.component_dir).ok())
        .flat_map(|queue| queue.tasks)
        .filter(|task| task.status == TaskStatus::Completed)
        .count()
}

fn sandbox_config(config: &ProjectConfig) -> Result<&crate::config::SandboxConfig> {
    config
        .sandbox
        .as_ref()
        .ok_or_else(|| KvistError::UnapprovedExecutionPolicy {
            reason: "sandbox configuration is absent".to_owned(),
        })
}

#[allow(clippy::too_many_arguments)]
fn run_stage(
    config: &ProjectConfig,
    project_dir: &Path,
    admission: &crate::vendor_command::ProtectedCargoAdmission<'_>,
    stage: &'static str,
    tests: TestSelection,
    timeout: Duration,
    output_limit: usize,
    cache: &mut crate::sandbox::RustBaselineCache,
    source: TaskSource<'_>,
    cancellation: &sav::CancellationToken,
    fix: bool,
    contexts: &[TaskContext],
) -> Result<StageOutcome> {
    let mut fixes_applied = 0usize;
    let mut changed: Vec<String> = Vec::new();
    // Which automatic fixes have already been tried for this stage.
    // Format tries `cargo fmt`; lint tries per-member clippy
    // `--fix` first, then `cargo fmt`; build and test try
    // `cargo fmt` only, to clean up formatting fall-out left by an
    // earlier stage's fixes (their real repair is the
    // cross-component session, which runs after this returns red).
    let mut tried: Vec<crate::sandbox::quality::QualityFix> = Vec::new();

    loop {
        let outcome = crate::sandbox::check_rust_workspace_stage(
            sandbox_config(config)?,
            project_dir,
            *admission,
            stage,
            tests.workspace(),
            timeout,
            output_limit,
            cache,
        )?;
        match outcome {
            crate::sandbox::WorkspaceStageOutcome::Cached => {
                return Ok(StageOutcome::green(stage, true, fixes_applied, changed));
            }
            crate::sandbox::WorkspaceStageOutcome::Ran(result) => {
                if result.output.status.success() {
                    return Ok(StageOutcome::green(stage, false, fixes_applied, changed));
                }
                if !fix {
                    return Ok(StageOutcome::failed(
                        stage,
                        fixes_applied,
                        changed,
                        stage_detail(&result),
                    ));
                }
                let Some(next_fix) = next_fix_for(stage, &tried) else {
                    return Ok(StageOutcome::failed(
                        stage,
                        fixes_applied,
                        changed,
                        stage_detail(&result),
                    ));
                };
                let outcome = apply_workspace_fix(
                    config,
                    project_dir,
                    admission,
                    source,
                    cancellation,
                    next_fix,
                    contexts,
                )?;
                tried.push(next_fix);
                if outcome.published.is_empty() {
                    // The fixer ran but changed nothing: try the next
                    // fixer (fmt after clippy --fix) rather than
                    // reporting failure before it had its turn. A
                    // fixer that could not run, by contrast, would
                    // fail the same way for the next fixer, so report
                    // its reason with the stage diagnostics.
                    if let Some(failure) = outcome.failure {
                        return Ok(StageOutcome::failed(
                            stage,
                            fixes_applied,
                            changed,
                            format!("{failure}\n\n{}", stage_detail(&result)),
                        ));
                    }
                    if next_fix_for(stage, &tried).is_none() {
                        return Ok(StageOutcome::failed(
                            stage,
                            fixes_applied,
                            changed,
                            format!(
                                "the available fixers changed nothing; the stage \
                                 still fails as observed:\n\n{}",
                                stage_detail(&result)
                            ),
                        ));
                    }
                    continue;
                }
                fixes_applied += 1;
                for path in outcome.published {
                    if !changed.contains(&path) {
                        changed.push(path);
                    }
                }
                if fixes_applied > MAX_FIX_ROUNDS {
                    return Ok(StageOutcome::failed(
                        stage,
                        fixes_applied,
                        changed,
                        stage_detail(&result),
                    ));
                }
            }
        }
    }
}

/// The next automatic fix for a stage, in order. Format runs
/// `cargo fmt`. Lint runs one package-scoped `cargo clippy --fix`
/// per member first, then `cargo fmt` — the reformat likely needed
/// afterwards. Build and tests run `cargo fmt` only: formatting is
/// the only mechanical change that cannot alter behaviour, and a
/// compile or test failure that survives it goes to the
/// cross-component repair session, which may edit source and tests
/// (never weakening them). Tests are never edited by a mechanical
/// fixer.
fn next_fix_for(
    stage: &str,
    tried: &[crate::sandbox::quality::QualityFix],
) -> Option<crate::sandbox::quality::QualityFix> {
    use crate::sandbox::quality::QualityFix;
    match stage {
        "format" | "build" | "test" => {
            if !tried.contains(&QualityFix::Rustfmt) {
                Some(QualityFix::Rustfmt)
            } else {
                None
            }
        }
        "lint" => {
            if !tried.contains(&QualityFix::Clippy) {
                Some(QualityFix::Clippy)
            } else if !tried.contains(&QualityFix::Rustfmt) {
                Some(QualityFix::Rustfmt)
            } else {
                None
            }
        }
        _ => None,
    }
}

fn stage_detail(result: &crate::sandbox::ExecutionResult) -> String {
    let stderr = String::from_utf8_lossy(&result.output.stderr);
    let stdout = String::from_utf8_lossy(&result.output.stdout);
    let text = if !stderr.trim().is_empty() {
        stderr
    } else {
        stdout
    };
    const MAX: usize = 8192;
    if text.len() <= MAX {
        text.trim().to_owned()
    } else {
        // Keep the tail, not the head: a cold-scratch build fills the
        // first 8 KiB with `Compiling …` progress lines, while the
        // diagnostic that explains the failure (compiler errors, the
        // failing test's assertion) is always at the end. Truncating
        // the head made a red stage report look like it stopped
        // mid-compile, so repair could not identify an owning
        // component and had to escalate without evidence.
        let mut start = text.len() - MAX;
        while !text.is_char_boundary(start) {
            start += 1;
        }
        format!("…{}", text[start..].trim())
    }
}

/// Project-relative `src`/`tests` roots for every runnable component,
/// plus the root `src`/`tests` when the project itself is a package.
/// These are the only paths the fixer may ever stage or publish.
fn workspace_fix_roots(project_dir: &Path, contexts: &[TaskContext]) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    for context in contexts {
        let Ok(relative) = context.component_dir.strip_prefix(project_dir) else {
            continue;
        };
        for sub in ["src", "tests"] {
            let root = relative.join(sub);
            if context.component_dir.join(sub).is_dir() && seen.insert(root.clone()) {
                roots.push(root);
            }
        }
    }
    // The project root itself is a fixer root only when it is a
    // package, not a bare virtual workspace: the root `tests/`
    // directory is the reserved home of the blackbox external suites
    // (`tests/<member>/contract.rs`), mounted read-only for the check
    // stages, and the fixer must never stage or publish into it. Only
    // a manifest with a `package` table makes the root's own `src/` and
    // `tests/` local package material.
    if project_dir.join("Cargo.toml").is_file() && root_is_package(project_dir) {
        for sub in ["src", "tests"] {
            let root = PathBuf::from(sub);
            if project_dir.join(sub).is_dir() && seen.insert(root.clone()) {
                roots.push(root);
            }
        }
    }
    // The flat public-contract suites (`tests/<member>/contract.rs`)
    // are the write scope of every contract-test phase, and
    // `cargo fmt --check` covers them. They are fixer roots for the
    // same reason the component `src/`/`tests/` are: formatting is
    // enforced by fixing it, never by reporting it. (Clippy
    // `--fix` never stages them; only the `cargo fmt` pass does,
    // because its staging is prefix-based and the suites are the
    // only Rust material under `tests/`.)
    let suites = PathBuf::from("tests");
    if project_dir.join(&suites).is_dir() && seen.insert(suites.clone()) {
        roots.push(suites);
    }
    roots.sort();
    roots
}

/// Whether the manifest at `project_dir` declares a `package` table.
/// A read error (missing, unreadable or non-UTF-8 manifest) is not a
/// package: the root `tests/` directory is then never treated as local
/// material. The manifest is read through the non-following bounded
/// reader so a link is never followed here either.
fn root_is_package(project_dir: &Path) -> bool {
    crate::file_io::read_text_bounded(&project_dir.join("Cargo.toml"), 1 << 20)
        .ok()
        .and_then(|text| toml::from_str::<toml::Value>(&text).ok())
        .is_some_and(|value| value.get("package").is_some())
}

/// What one fixer pass did. A pass that could not run at all is
/// reported as a failure with a reason, never silently as a no-op:
/// the stage that follows must say why `--fix` could not help, not
/// just repeat the pre-fix diagnostics.
struct FixOutcome {
    /// Project-relative paths published by this pass (empty when the
    /// fixer ran but changed nothing).
    published: Vec<String>,
    /// Why the pass could not run or its edits could not be trusted.
    failure: Option<String>,
}

impl FixOutcome {
    fn no_change() -> Self {
        Self {
            published: Vec::new(),
            failure: None,
        }
    }

    fn failed(reason: String) -> Self {
        Self {
            published: Vec::new(),
            failure: Some(reason),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_workspace_fix(
    config: &ProjectConfig,
    project_dir: &Path,
    admission: &crate::vendor_command::ProtectedCargoAdmission<'_>,
    source: TaskSource<'_>,
    cancellation: &sav::CancellationToken,
    fix: crate::sandbox::quality::QualityFix,
    contexts: &[TaskContext],
) -> Result<FixOutcome> {
    let roots_owned = workspace_fix_roots(project_dir, contexts);
    if roots_owned.is_empty() {
        return Ok(FixOutcome::failed(
            "no runnable component has a `src/` or `tests/` directory to fix".to_owned(),
        ));
    }
    let roots: Vec<&Path> = roots_owned.iter().map(PathBuf::as_path).collect();
    let policy = task_verification_policy(config)?;
    let make_execution = || crate::sandbox::ExecutionOptions {
        timeout: Some(Duration::from_secs(policy.timeout_seconds)),
        output_limit: Some(policy.max_output_bytes),
        live_stdout: None,
    };
    // Clippy is package-scoped: one pass per runnable member, each
    // staged over that member's own `src/` and `tests/`. Running it
    // once against the project root (a virtual workspace has no
    // `package` table) used to report the fixer as unavailable and
    // fix nothing at all. `cargo fmt` is workspace-wide, so it runs
    // once over the union of all fixer roots.
    let attempts: Vec<crate::sandbox::quality::FixAttempt> = match fix {
        crate::sandbox::quality::QualityFix::Clippy => {
            let mut attempts = Vec::new();
            for context in contexts {
                attempts.push(crate::sandbox::quality::run_for_package(
                    sandbox_config(config)?,
                    project_dir,
                    *admission,
                    &context.component_dir,
                    make_execution(),
                    cancellation,
                )?);
            }
            if attempts.is_empty() {
                return Ok(FixOutcome::failed(
                    "no runnable component has a package to fix with clippy".to_owned(),
                ));
            }
            attempts
        }
        _ => vec![crate::sandbox::quality::run(
            fix,
            sandbox_config(config)?,
            project_dir,
            *admission,
            source,
            &roots,
            make_execution(),
            cancellation,
            true,
        )?],
    };
    let mut edits: Vec<crate::sandbox::quality::FixEdit> = Vec::new();
    let mut failures: Vec<String> = Vec::new();
    for attempt in attempts {
        match attempt {
            crate::sandbox::quality::FixAttempt::Unavailable(reason) => {
                failures.push(format!(
                    "the {} fixer could not run: {reason}",
                    fix.command()
                ));
            }
            crate::sandbox::quality::FixAttempt::Ran(_, result) => match result {
                Ok(member_edits) => edits.extend(member_edits),
                Err(reason) => failures.push(format!(
                    "the {} fixer produced edits that could not be trusted: {reason}",
                    fix.command()
                )),
            },
        }
    }
    if edits.is_empty() && !failures.is_empty() {
        return Ok(FixOutcome::failed(format!(
            "{}; the stage was left as observed",
            failures.join("; ")
        )));
    }
    if edits.is_empty() {
        return Ok(FixOutcome::no_change());
    }
    let canonical = project_dir
        .canonicalize()
        .map_err(|source_error| KvistError::Io {
            operation: "resolve project root for workspace fix",
            path: project_dir.to_owned(),
            source: source_error,
        })?;
    let mut published = Vec::new();
    for edit in edits {
        // Belt and braces: the candidate already refuses non-`.rs`
        // edits, but never publish outside a fixer root.
        if !roots.iter().any(|root| {
            edit.relative_path
                .strip_prefix(root)
                .is_ok_and(|rest| !rest.as_os_str().is_empty())
        }) {
            return Err(KvistError::AgentEvidenceFailed {
                reason: "workspace fixer candidate is outside the approved write roots".into(),
            });
        }
        quality_fix::publish(&canonical.join(&edit.relative_path), &edit)?;
        published.push(edit.relative_path.to_string_lossy().into_owned());
    }
    Ok(FixOutcome {
        published,
        failure: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::quality::QualityFix;

    #[test]
    fn lint_fixes_run_clippy_first_then_fmt() {
        assert_eq!(next_fix_for("lint", &[]), Some(QualityFix::Clippy));
        assert_eq!(
            next_fix_for("lint", &[QualityFix::Clippy]),
            Some(QualityFix::Rustfmt)
        );
        assert_eq!(
            next_fix_for("lint", &[QualityFix::Clippy, QualityFix::Rustfmt]),
            None
        );
    }

    #[test]
    fn stage_detail_keeps_the_failure_at_the_end_of_a_long_log() {
        // A cold-scratch test build emits thousands of `Compiling`
        // lines before the diagnostic; the report must show the tail
        // (the error and failing test), not the head.
        let mut stderr = String::new();
        for i in 0..400 {
            stderr.push_str(&format!("   Compiling crate-{i} v1.0.0\n"));
        }
        stderr.push_str("error: test `some_test` failed: assertion `left == right` failed\n");
        let result = crate::sandbox::ExecutionResult {
            output: std::process::Output {
                status: {
                    use std::os::unix::process::ExitStatusExt;
                    std::process::ExitStatus::from_raw(256)
                },
                stdout: Vec::new(),
                stderr: stderr.into_bytes(),
            },
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        };
        let detail = stage_detail(&result);
        assert!(
            detail.starts_with('…'),
            "long details are marked truncated: {detail:?}"
        );
        assert!(
            detail.contains("error: test `some_test` failed"),
            "the diagnostic at the end survives: {detail:?}"
        );
        assert!(
            !detail.contains("Compiling crate-0 "),
            "the head of the log is dropped: {detail:?}"
        );
        assert!(
            detail.len() <= 8192 + 4,
            "detail stays bounded: {}",
            detail.len()
        );
    }

    #[test]
    fn build_and_test_only_try_formatting() {
        // Compile and test failures are repaired by the
        // cross-component session, not by a mechanical fixer; the
        // only mechanical pass they get is `cargo fmt` for fall-out.
        assert_eq!(next_fix_for("build", &[]), Some(QualityFix::Rustfmt));
        assert_eq!(next_fix_for("build", &[QualityFix::Rustfmt]), None);
        assert_eq!(next_fix_for("test", &[]), Some(QualityFix::Rustfmt));
        assert_eq!(next_fix_for("test", &[QualityFix::Rustfmt]), None);
    }

    #[test]
    fn format_only_tries_rustfmt() {
        assert_eq!(next_fix_for("format", &[]), Some(QualityFix::Rustfmt));
        assert_eq!(next_fix_for("format", &[QualityFix::Rustfmt]), None);
    }

    #[test]
    fn commit_groups_are_per_component_and_kind() {
        let root = PathBuf::from("/project");
        let contexts = vec![
            TaskContext {
                project_dir: root.clone(),
                component_path: PathBuf::from("a"),
                component_dir: root.join("a"),
            },
            TaskContext {
                project_dir: root.clone(),
                component_path: PathBuf::from("b"),
                component_dir: root.join("b"),
            },
        ];
        let stages = vec![
            StageOutcome::green(
                "format",
                false,
                1,
                vec!["a/src/lib.rs".to_owned(), "b/src/lib.rs".to_owned()],
            ),
            StageOutcome::green(
                "lint",
                false,
                1,
                vec![
                    "a/src/lib.rs".to_owned(),
                    "a/src/other.rs".to_owned(),
                    "b/src/other.rs".to_owned(),
                ],
            ),
            StageOutcome::green("build", false, 0, Vec::new()),
            StageOutcome::green("test", false, 0, Vec::new()),
        ];
        let groups = commit_groups(&contexts, &stages);
        // `a/src/lib.rs` is changed by format and lint: it is
        // committed once, under format.
        assert_eq!(
            groups,
            vec![
                ("a".to_owned(), "format", vec!["a/src/lib.rs".to_owned()]),
                ("b".to_owned(), "format", vec!["b/src/lib.rs".to_owned()]),
                ("a".to_owned(), "lint", vec!["a/src/other.rs".to_owned()]),
                ("b".to_owned(), "lint", vec!["b/src/other.rs".to_owned()]),
            ]
        );
    }

    #[test]
    fn a_noop_clippy_pass_still_leaves_fmt_to_try() {
        // `cargo clippy --fix` changing nothing must not end the fix
        // loop before `cargo fmt` has run: the loop only gives up
        // when no untried fixer remains or a fixer could not run.
        let tried = vec![QualityFix::Clippy];
        assert_eq!(next_fix_for("lint", &tried), Some(QualityFix::Rustfmt));
        let tried = vec![QualityFix::Clippy, QualityFix::Rustfmt];
        assert_eq!(next_fix_for("lint", &tried), None);
    }

    #[test]
    fn fix_outcome_distinguishes_no_change_from_could_not_run() {
        let no_change = FixOutcome::no_change();
        assert!(no_change.published.is_empty());
        assert!(no_change.failure.is_none());

        let failed = FixOutcome::failed("quality candidate exceeds its source byte limit".into());
        assert!(failed.published.is_empty());
        assert_eq!(
            failed.failure.as_deref(),
            Some("quality candidate exceeds its source byte limit")
        );
    }

    #[test]
    fn fix_roots_cover_members_and_the_root_package() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        for (member, has_tests) in [("a", true), ("b", false)] {
            let dir = root.join(member);
            std::fs::create_dir_all(dir.join("src")).unwrap();
            if has_tests {
                std::fs::create_dir_all(dir.join("tests")).unwrap();
            }
        }
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname='root'\nversion='0.1.0'",
        )
        .unwrap();
        let contexts = vec![
            TaskContext {
                project_dir: root.to_path_buf(),
                component_path: PathBuf::from("a"),
                component_dir: root.join("a"),
            },
            TaskContext {
                project_dir: root.to_path_buf(),
                component_path: PathBuf::from("b"),
                component_dir: root.join("b"),
            },
        ];
        let roots = workspace_fix_roots(root, &contexts);
        assert_eq!(
            roots,
            vec![
                PathBuf::from("a/src"),
                PathBuf::from("a/tests"),
                PathBuf::from("b/src"),
                PathBuf::from("src"),
            ]
        );
    }

    #[test]
    fn fix_roots_include_the_flat_contract_suites() {
        // `tests/<member>/` at the project root is the reserved home of
        // the blackbox external contract suites: a virtual workspace
        // manifest (no `package` table) must not make the root `src/`
        // a fixer root, but the flat suites themselves are formatting
        // fixer roots, because `cargo fmt --check` covers them and
        // formatting is enforced by fixing it, never merely reported.
        // Clippy `--fix` never stages them (it is package-scoped and
        // stages only each member's own `src/`/`tests/`).
        let project = tempfile::tempdir().unwrap();
        let root = project.path();
        for member in ["a", "b"] {
            std::fs::create_dir_all(root.join(member).join("src")).unwrap();
        }
        std::fs::create_dir_all(root.join("tests/a")).unwrap();
        std::fs::create_dir_all(root.join("tests/b")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[workspace]\nmembers = [\"a\", \"b\"]\n",
        )
        .unwrap();
        let contexts = vec![
            TaskContext {
                project_dir: root.to_path_buf(),
                component_path: PathBuf::from("a"),
                component_dir: root.join("a"),
            },
            TaskContext {
                project_dir: root.to_path_buf(),
                component_path: PathBuf::from("b"),
                component_dir: root.join("b"),
            },
        ];
        assert_eq!(
            workspace_fix_roots(root, &contexts),
            vec![
                PathBuf::from("a/src"),
                PathBuf::from("b/src"),
                PathBuf::from("tests"),
            ],
            "a virtual workspace root owns no local src/tests, but the flat \
             contract suites under tests/ are formatting fixer roots"
        );
        // Adding a `package` table makes the root's own `src/`/`tests/`
        // local package material, still distinct from `tests/<member>/`.
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname='root'\nversion='0.1.0'\n",
        )
        .unwrap();
        assert_eq!(
            workspace_fix_roots(root, &contexts),
            vec![
                PathBuf::from("a/src"),
                PathBuf::from("b/src"),
                PathBuf::from("src"),
                PathBuf::from("tests"),
            ],
            "the root package's own tests/ and the flat contract suites \
             under tests/ are both formatting fixer roots"
        );
    }

    #[test]
    fn test_selection_labels_and_workspace_mapping_cover_each_kind() {
        assert_eq!(TestSelection::default(), TestSelection::Both);
        for (selection, label, workspace) in [
            (
                TestSelection::UnitOnly,
                "test (unit only)",
                crate::sandbox::WorkspaceTestSelection::UnitOnly,
            ),
            (
                TestSelection::IntegrationOnly,
                "test (integration only)",
                crate::sandbox::WorkspaceTestSelection::IntegrationOnly,
            ),
            (
                TestSelection::Both,
                "test (unit and integration)",
                crate::sandbox::WorkspaceTestSelection::Both,
            ),
        ] {
            assert_eq!(selection.stage_label(), label);
            assert_eq!(selection.workspace(), workspace);
        }
        let unit_only = VerifyReport {
            project_dir: PathBuf::from("/project"),
            fix: false,
            tests: TestSelection::UnitOnly,
            stages: vec![StageOutcome::green("test (unit only)", false, 0, vec![])],
            validated_without_change: 0,
            guidance: String::new(),
            binary_identity: "test".to_owned(),
            cross_component: false,
            repair: None,
            commit_requested: false,
            commits: Vec::new(),
        };
        assert_eq!(unit_only.to_json()["tests"], "test (unit only)");
    }

    #[test]
    fn green_report_counts_only_when_all_stages_pass() {
        let green = VerifyReport {
            project_dir: PathBuf::from("/project"),
            fix: false,
            tests: TestSelection::default(),
            stages: vec![
                StageOutcome::green("lint", true, 0, vec![]),
                StageOutcome::green("build", false, 0, vec![]),
                StageOutcome::green("test (unit and integration)", false, 0, vec![]),
            ],
            validated_without_change: 4,
            guidance: String::new(),
            binary_identity: "test".to_owned(),
            cross_component: false,
            repair: None,
            commit_requested: false,
            commits: Vec::new(),
        };
        assert!(green.green());
        assert_eq!(green.to_json()["status"], "success");
        assert_eq!(green.to_json()["validated_without_change"], 4);

        let red = VerifyReport {
            stages: vec![
                StageOutcome::green("lint", false, 0, vec![]),
                StageOutcome::failed("build", 0, vec![], "error".to_owned()),
                StageOutcome::green("test (unit and integration)", false, 0, vec![]),
            ],
            ..green.clone()
        };
        assert!(!red.green());
        assert_eq!(red.to_json()["status"], "error");
    }
}
