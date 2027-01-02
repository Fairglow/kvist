//! Whole-workspace format, lint, build and test verification. Formatting is
//! enforced on every run. `--fix` also attempts Clippy suggestions and scoped
//! Developer repair on observed failures. Edits are staged privately and
//! published against matching preimages; later edits invalidate earlier
//! verdicts. Only a green final workspace is eligible for `--commit`.

use std::time::Duration;
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use serde_json::json;

use super::{
    TaskContext, checked_execution_approval, cross_component, quality_fix, read_queue,
    task_verification_policy, workspace_run_components,
};
use crate::{
    KvistError, Result, config::ProjectConfig, context, sandbox::TaskSource, task_queue::TaskStatus,
};
use cross_component::session::RepairOutcome;

mod commit;
mod languages;

/// The four stages, in the order a user experiences them: format
/// first (cheapest, and clippy's `--fix` output is the most likely
/// to require reformatting), then lint, then build, then tests.
const STAGES: [&str; 4] = ["format", "lint", "build", "test"];

/// What one `--fix` run may do, beyond checking.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) struct VerifyOptions {
    /// Run the mechanical fixers (`cargo fmt`, workspace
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

/// Maximum sweeps that can publish fixes; the last sweep only checks.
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
    /// A failed process with an actual quality verdict may be sent for repair.
    observed: bool,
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
            observed: true,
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
            observed: true,
            cached: false,
            fixes_applied,
            changed,
            detail,
        }
    }

    fn retain_changes(&mut self, earlier: Self) {
        self.fixes_applied += earlier.fixes_applied;
        self.changed.extend(earlier.changed);
        self.changed.sort();
        self.changed.dedup();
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
    pub(crate) tests: &'static str,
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
            "tests": self.tests,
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

/// Run project-wide verification with the internal caller's repair policy.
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
    let report = match run_with_options(
        &project,
        VerifyOptions {
            fix: true,
            cross_component: true,
            commit: false,
        },
        TestSelection::Both,
    ) {
        Ok(report) => report,
        Err(error) => {
            return format!(
                "cross-component repair could not run whole-workspace verification: {error}"
            );
        }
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

    let lane = languages::Lane::select(&project_dir, &policy, tests)?;
    let stage_names = lane.stages().to_vec();
    let contexts = workspace_run_components(&project_dir)?;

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

    let source = TaskSource {
        project_dir: &project_dir,
        component_dir: &project_dir,
    };
    let cancellation = sav::CancellationToken::new();
    let mut checks = WorkspaceChecks {
        lane,
        config: &config,
        admission,
        source,
        cancellation: &cancellation,
        timeout,
        output_limit,
        tests,
        cache: crate::sandbox::RustBaselineCache::default(),
        published: BTreeMap::new(),
    };
    let mut stages = Vec::new();
    let mut repair_notes = Vec::new();
    let commit_start = (options.commit
        && options.fixing()
        && config.task_run.commit != crate::config::CommitFrequency::Manual)
        .then(|| commit::Start::capture(&project_dir, config.vcs));
    let mut attempts = [0; STAGES.len()];
    for sweep in 0..=MAX_FIX_ROUNDS {
        let mut previous = std::mem::take(&mut stages).into_iter();
        let mut invalidated = false;
        for (index, &stage) in stage_names.iter().enumerate() {
            let may_fix = sweep < MAX_FIX_ROUNDS;
            let mut outcome = checks.run_stage(stage, may_fix && (fix || index == 0))?;
            if may_fix
                && cross_component
                && outcome.observed
                && !outcome.passed
                && attempts[index] < MAX_REPAIR_ATTEMPTS
            {
                attempts[index] += 1;
                let mut had_changes = false;
                let repair = checks.repair_scope().and_then(|scope| {
                    cross_component::session::repair_stage(
                        &project_dir,
                        &config,
                        scope,
                        stage,
                        &outcome.detail,
                        &cancellation,
                        |stage, edits, remaining| checks.candidate(stage, edits, remaining),
                    )
                });
                match repair {
                    Ok(RepairOutcome::Candidate(edits)) => {
                        match repair_record(&project_dir, stage, &edits) {
                            Ok(record) => {
                                for edit in &edits {
                                    match quality_fix::publish(
                                        &project_dir.join(&edit.relative_path),
                                        edit,
                                    ) {
                                        Ok(()) => {
                                            had_changes = true;
                                            remember_edit(&mut checks.published, edit);
                                            outcome.changed.push(
                                                edit.relative_path.to_string_lossy().into_owned(),
                                            );
                                        }
                                        Err(error) => {
                                            repair_notes.push(format!(
                                                "Repair publication for `{stage}` stopped: {error}. See `{}` for the candidate.",
                                                record.display()
                                            ));
                                            break;
                                        }
                                    }
                                }
                                if had_changes {
                                    outcome.fixes_applied += 1;
                                    let mut recheck = checks.run_stage(stage, false)?;
                                    recheck.retain_changes(outcome);
                                    outcome = recheck;
                                    repair_notes.push(format!(
                                        "Agent repair for `{stage}` {}; candidate recorded in `{}`.",
                                        if outcome.passed { "passed its live recheck" } else { "still fails its live recheck" },
                                        record.display()
                                    ));
                                }
                            }
                            Err(error) => repair_notes
                                .push(format!("Repair for `{stage}` was not published: {error}")),
                        }
                    }
                    Ok(RepairOutcome::Escalated(escalation)) => {
                        attempts[index] = MAX_REPAIR_ATTEMPTS;
                        repair_notes.push(format!(
                            "Agent repair for `{stage}` escalated; no component plan was staged. {}",
                            escalation.scheduling_hint()
                        ));
                    }
                    Ok(RepairOutcome::Unavailable(reason)) => {
                        attempts[index] = MAX_REPAIR_ATTEMPTS;
                        repair_notes.push(format!(
                            "Agent repair for `{stage}` did not succeed: {reason}"
                        ));
                    }
                    Err(KvistError::Sav(sav::Error::Cancelled)) => {
                        return Err(KvistError::Sav(sav::Error::Cancelled));
                    }
                    Err(error) => {
                        attempts[index] = MAX_REPAIR_ATTEMPTS;
                        repair_notes.push(format!("Agent repair for `{stage}` failed: {error}"));
                    }
                }
            }
            // Earlier results precede these edits. Repeat from format so the
            // final report (and any commit) uses the final workspace.
            invalidated |= index > 0 && !outcome.changed.is_empty();
            if let Some(earlier) = previous.next() {
                outcome.retain_changes(earlier);
            }
            stages.push(outcome);
        }
        if !invalidated {
            break;
        }
    }

    let mut commits = Vec::new();
    if stages.iter().all(|stage| stage.passed) && options.commit {
        let paths = std::mem::take(&mut checks.published);
        if let Some(start) = commit_start.filter(|_| !paths.is_empty()) {
            match start.and_then(|start| {
                commit::publish(&project_dir, start, paths, |snapshot| {
                    for &stage in &stage_names {
                        let (passed, detail) =
                            checks.check(snapshot, stage, &[], checks.timeout)?;
                        if !passed {
                            return Err(KvistError::VcsCommitFailed {
                                reason: format!(
                                    "exact commit candidate failed `{}`: {detail}",
                                    checks.label(stage)
                                ),
                            });
                        }
                    }
                    Ok(())
                })
            }) {
                Ok(Some(record)) => commits.push(record),
                Ok(None) => (),
                Err(KvistError::Sav(sav::Error::Cancelled)) => {
                    return Err(KvistError::Sav(sav::Error::Cancelled));
                }
                Err(error) => {
                    stages.push(StageOutcome::failed("commit", 0, vec![], error.to_string()))
                }
            }
        } else if config.task_run.commit == crate::config::CommitFrequency::Manual {
            repair_notes.push("Commit skipped by `task_run.commit = \"manual\"`.".into());
        }
    }
    let green = stages.iter().all(|stage| stage.passed);
    let validated_without_change = if green {
        count_completed_tasks(&contexts)
    } else {
        0
    };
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
        let next = if failed.contains(&"commit") {
            "Review the commit diagnostic; verification of the live checkout alone does not authorize publication."
        } else if fix {
            "Review the remaining diagnostics and repair outcome. Intent, API, and dependency changes need a component task."
        } else {
            "Use `kvist verify --fix` to attempt mechanical and agent-assisted repairs."
        };
        format!(
            "Workspace verification failed at: {}. {next}",
            failed.join(", ")
        )
    };

    let tests = checks.label("test");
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

fn repair_record(
    project: &Path,
    stage: &str,
    edits: &[crate::sandbox::quality::FixEdit],
) -> std::io::Result<PathBuf> {
    use nix::{
        errno::Errno,
        sys::stat::{Mode, mkdirat},
    };
    use std::os::fd::AsRawFd;
    let root = crate::file_io::open_directory_no_links(project)?;
    let private = Mode::S_IRWXU;
    match mkdirat(&root, ".kvist", private) {
        Ok(()) | Err(Errno::EEXIST) => (),
        Err(error) => return Err(error.into()),
    }
    let runtime = crate::file_io::open_directory_no_links(&project.join(".kvist"))?;
    match mkdirat(&runtime, "repair", private) {
        Ok(()) | Err(Errno::EEXIST) => (),
        Err(error) => return Err(error.into()),
    }
    let retained = project.join(".kvist/repair");
    let directory = crate::file_io::open_directory_no_links(&retained)?;
    let pinned = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
    let mut file = tempfile::Builder::new()
        .prefix(stage)
        .suffix(".json")
        .tempfile_in(pinned)?;
    serde_json::to_writer_pretty(
        file.as_file_mut(),
        &json!({
            "schema_version": 1, "stage": stage,
            "candidate": edits.iter().map(|edit| json!({
                "path": edit.relative_path,
                "original_digest": edit.original_digest.as_ref().map(|digest| format!("sha256:{digest}")),
                "contents": edit.contents
            })).collect::<Vec<_>>(),
        }),
    )?;
    file.as_file().sync_all()?;
    let (_, path) = file.keep()?;
    directory.sync_all()?;
    let name = path
        .file_name()
        .ok_or_else(|| std::io::Error::other("repair record has no filename"))?;
    Ok(PathBuf::from(".kvist/repair").join(name))
}

struct WorkspaceChecks<'a> {
    lane: languages::Lane,
    config: &'a ProjectConfig,
    admission: crate::vendor_command::ProtectedCargoAdmission<'a>,
    source: TaskSource<'a>,
    cancellation: &'a sav::CancellationToken,
    timeout: Duration,
    output_limit: usize,
    tests: TestSelection,
    cache: crate::sandbox::RustBaselineCache,
    published: BTreeMap<String, String>,
}

impl WorkspaceChecks<'_> {
    fn label(&self, stage: &'static str) -> &'static str {
        if stage == "test" && !matches!(self.lane, languages::Lane::Cargo) {
            "test (project command)"
        } else if stage == "test" {
            self.tests.stage_label()
        } else {
            stage
        }
    }

    fn run_stage(&mut self, stage: &'static str, fix: bool) -> Result<StageOutcome> {
        if !matches!(self.lane, languages::Lane::Cargo) {
            let label = self.label(stage);
            return match self.check(self.source.project_dir, stage, &[], self.timeout) {
                Ok((true, _)) => Ok(StageOutcome::green(label, false, 0, vec![])),
                Ok((false, detail)) => Ok(StageOutcome::failed(label, 0, vec![], detail)),
                Err(KvistError::Sav(sav::Error::Cancelled)) => {
                    Err(KvistError::Sav(sav::Error::Cancelled))
                }
                Err(error) => {
                    let mut failed = StageOutcome::failed(
                        label,
                        0,
                        vec![],
                        format!("No verification verdict: {error}"),
                    );
                    failed.observed = false;
                    Ok(failed)
                }
            };
        }
        run_stage(
            self.config,
            self.source.project_dir,
            &self.admission,
            self.label(stage),
            self.tests,
            self.timeout,
            self.output_limit,
            &mut self.cache,
            self.source,
            self.cancellation,
            fix,
            &mut self.published,
        )
    }

    fn candidate(
        &mut self,
        stage: &str,
        edits: &[crate::sandbox::quality::FixEdit],
        remaining: Duration,
    ) -> Result<(bool, String)> {
        self.check(
            self.source.project_dir,
            stage,
            edits,
            self.timeout.min(remaining),
        )
    }

    fn repair_scope(&self) -> Result<crate::sandbox::WorkspaceRepairScope> {
        if matches!(self.lane, languages::Lane::Cargo) {
            crate::sandbox::workspace_repair_scope(
                sandbox_config(self.config)?,
                self.source.project_dir,
            )
        } else {
            Ok(crate::sandbox::WorkspaceRepairScope::default())
        }
    }

    fn check(
        &mut self,
        source: &Path,
        stage: &str,
        edits: &[crate::sandbox::quality::FixEdit],
        timeout: Duration,
    ) -> Result<(bool, String)> {
        if !matches!(self.lane, languages::Lane::Cargo) {
            if stage != "test" {
                return Err(KvistError::AgentEvidenceFailed {
                    reason: format!("the project verification lane has no `{stage}` check"),
                });
            }
            let result = self.lane.check(
                self,
                source,
                edits,
                crate::sandbox::ExecutionOptions {
                    timeout: Some(timeout),
                    output_limit: Some(self.output_limit),
                    live_stdout: None,
                },
            )?;
            return Ok((result.output.status.success(), stage_detail(&result)));
        }
        match crate::sandbox::check_rust_workspace_stage(
            sandbox_config(self.config)?,
            self.source.project_dir,
            self.admission,
            source,
            stage,
            self.tests.workspace(),
            timeout,
            self.output_limit,
            &mut self.cache,
            self.cancellation,
            edits,
        )? {
            crate::sandbox::WorkspaceStageOutcome::Cached => Ok((true, String::new())),
            crate::sandbox::WorkspaceStageOutcome::Ran(result) => {
                Ok((result.output.status.success(), stage_detail(&result)))
            }
        }
    }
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
    published: &mut BTreeMap<String, String>,
) -> Result<StageOutcome> {
    let mut fixes_applied = 0usize;
    let mut changed: Vec<String> = Vec::new();
    let mut tried: Vec<crate::sandbox::quality::QualityFix> = Vec::new();
    let mut notes = Vec::new();

    loop {
        let outcome = match crate::sandbox::check_rust_workspace_stage(
            sandbox_config(config)?,
            project_dir,
            *admission,
            project_dir,
            stage,
            tests.workspace(),
            timeout,
            output_limit,
            cache,
            cancellation,
            &[],
        ) {
            Ok(outcome) => outcome,
            Err(KvistError::Sav(sav::Error::Cancelled)) => {
                return Err(KvistError::Sav(sav::Error::Cancelled));
            }
            Err(error) => {
                notes.push(format!("No verification verdict: {error}"));
                let mut outcome =
                    StageOutcome::failed(stage, fixes_applied, changed, notes.join("\n\n"));
                outcome.observed = false;
                return Ok(outcome);
            }
        };
        match outcome {
            crate::sandbox::WorkspaceStageOutcome::Cached => {
                return Ok(StageOutcome::green(stage, true, fixes_applied, changed));
            }
            crate::sandbox::WorkspaceStageOutcome::Ran(result) => {
                if result.output.status.success() {
                    return Ok(StageOutcome::green(stage, false, fixes_applied, changed));
                }
                let Some(next_fix) = fix.then(|| next_fix_for(stage, &tried)).flatten() else {
                    notes.push(stage_detail(&result));
                    return Ok(StageOutcome::failed(
                        stage,
                        fixes_applied,
                        changed,
                        notes.join("\n\n"),
                    ));
                };
                let outcome = match apply_workspace_fix(
                    config,
                    project_dir,
                    admission,
                    source,
                    cancellation,
                    next_fix,
                ) {
                    Ok(outcome) => outcome,
                    Err(KvistError::Sav(sav::Error::Cancelled)) => {
                        return Err(KvistError::Sav(sav::Error::Cancelled));
                    }
                    Err(error) => {
                        FixOutcome::failed(format!("{} fixer failed: {error}", next_fix.command()))
                    }
                };
                tried.push(next_fix);
                if let Some(failure) = outcome.failure {
                    notes.push(failure);
                }
                if outcome.published.is_empty() {
                    continue;
                }
                fixes_applied += 1;
                for edit in outcome.published {
                    remember_edit(published, &edit);
                    let path = edit.relative_path.to_string_lossy().into_owned();
                    if !changed.contains(&path) {
                        changed.push(path);
                    }
                }
            }
        }
    }
}

/// The next automatic fix for a stage, in order. Format runs
/// `cargo fmt`. Lint runs workspace `cargo clippy --fix`
/// first, then `cargo fmt` — the reformat likely needed
/// afterwards. Build and test failures go straight to agent repair.
fn next_fix_for(
    stage: &str,
    tried: &[crate::sandbox::quality::QualityFix],
) -> Option<crate::sandbox::quality::QualityFix> {
    use crate::sandbox::quality::QualityFix;
    match stage {
        "format" => {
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
    // Cargo reports test assertions in stdout and compile/runner diagnostics
    // in stderr. Keep the tail of each so one cannot hide the other.
    const MAX: usize = 8192;
    let streams = [stdout.trim(), stderr.trim()];
    let limit = if streams.iter().any(|text| text.is_empty()) {
        MAX
    } else {
        MAX / 2
    };
    streams
        .into_iter()
        .filter(|text| !text.is_empty())
        .map(|text| {
            let start = text.ceil_char_boundary(text.len().saturating_sub(limit));
            if start == 0 {
                text.to_owned()
            } else {
                format!("…{}", text[start..].trim())
            }
        })
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// What one fixer pass did. A pass that could not run at all is
/// reported as a failure with a reason, never silently as a no-op:
/// the stage that follows must say why `--fix` could not help, not
/// just repeat the pre-fix diagnostics.
struct FixOutcome {
    /// Project-relative paths published by this pass (empty when the
    /// fixer ran but changed nothing).
    published: Vec<crate::sandbox::quality::FixEdit>,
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
) -> Result<FixOutcome> {
    let sandbox = sandbox_config(config)?;
    let scope = crate::sandbox::workspace_repair_scope(sandbox, project_dir)?;
    if scope.roots.is_empty() {
        return Ok(FixOutcome::failed(
            "no projected Cargo package has a source or test root to fix".to_owned(),
        ));
    }
    let roots: Vec<&Path> = scope.roots.iter().map(PathBuf::as_path).collect();
    let policy = task_verification_policy(config)?;
    let execution = crate::sandbox::ExecutionOptions {
        timeout: Some(Duration::from_secs(policy.timeout_seconds)),
        output_limit: Some(policy.max_output_bytes),
        live_stdout: None,
    };
    use crate::sandbox::quality::FixAttempt;
    let edits = match crate::sandbox::quality::run(
        fix,
        sandbox,
        project_dir,
        *admission,
        source,
        &roots,
        execution,
        cancellation,
        true,
    )? {
        FixAttempt::Unavailable(reason) => {
            return Ok(FixOutcome::failed(format!(
                "the {} fixer could not run: {reason}",
                fix.command()
            )));
        }
        FixAttempt::Ran(run, _) if run.cancelled || sav::take_interrupted() => {
            return Err(KvistError::Sav(sav::Error::Cancelled));
        }
        FixAttempt::Ran(run, _)
            if !run.output.status.success()
                || run.timed_out
                || run.output_limit_exceeded
                || run.process_limit_exceeded() =>
        {
            return Ok(FixOutcome::failed(format!(
                "the {} fixer failed ({}): {}",
                fix.command(),
                run.output.status,
                stage_detail(&run)
            )));
        }
        FixAttempt::Ran(_, Err(reason)) => {
            return Ok(FixOutcome::failed(format!(
                "the {} fixer produced edits that could not be trusted: {reason}",
                fix.command()
            )));
        }
        FixAttempt::Ran(_, Ok(edits)) => edits,
    };
    let mut failures: Vec<String> = Vec::new();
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
        if !cross_component::is_source(&edit.relative_path)
            || !roots
                .iter()
                .any(|root| edit.relative_path.starts_with(root))
        {
            return Err(KvistError::AgentEvidenceFailed {
                reason: "workspace fixer candidate is outside the approved write roots".into(),
            });
        }
        match quality_fix::publish(&canonical.join(&edit.relative_path), &edit) {
            Ok(()) => published.push(edit),
            Err(error) => failures.push(format!(
                "could not publish `{}`: {error}",
                edit.relative_path.display()
            )),
        }
    }
    Ok(FixOutcome {
        published,
        failure: (!failures.is_empty()).then(|| failures.join("; ")),
    })
}

fn remember_edit(
    published: &mut BTreeMap<String, String>,
    edit: &crate::sandbox::quality::FixEdit,
) {
    use sha2::{Digest, Sha256};
    published.insert(
        edit.relative_path.to_string_lossy().into_owned(),
        hex::encode(Sha256::digest(edit.contents.as_bytes())),
    );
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
                stdout: b"assertion failed in test stdout".to_vec(),
                stderr: stderr.into_bytes(),
            },
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        };
        let detail = stage_detail(&result);
        assert!(
            detail.starts_with("assertion failed in test stdout\n\n…"),
            "{detail:?}"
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
    fn build_and_test_failures_skip_mechanical_fixers() {
        assert_eq!(next_fix_for("build", &[]), None);
        assert_eq!(next_fix_for("test (unit only)", &[]), None);
    }

    #[test]
    fn format_only_tries_rustfmt() {
        assert_eq!(next_fix_for("format", &[]), Some(QualityFix::Rustfmt));
        assert_eq!(next_fix_for("format", &[QualityFix::Rustfmt]), None);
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
            tests: TestSelection::UnitOnly.stage_label(),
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
            tests: TestSelection::default().stage_label(),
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
