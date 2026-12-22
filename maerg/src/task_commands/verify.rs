//! `kvist verify`: one whole-project quality check, and with `--fix`
//! one project-wide fixer pass.
//!
//! This is an *operation*, not a queue. Per-component `TODOS.yaml`
//! queues remain the reviewed, revision-bound authority; nothing here
//! rewrites a queue, moves a task, or grants an authoring session. The
//! check runs lint, build and tests for every workspace member in a
//! single projection, so a fix that satisfies one component cannot
//! silently break another without being seen.
//!
//! `--fix` runs the project's own tools first — `cargo clippy --fix`
//! and then `cargo fmt` — in one staged, digest-pinned pass over the
//! union of every runnable member's `src/` and `tests/` (the candidate
//! bounds in `sandbox::quality` are sized for a whole workspace, not a
//! single component, so the union always fits). Edits are
//! published only for `.rs` files that already existed and still match
//! the digest the fixer observed. A fixer that changed nothing still
//! leaves the next fixer to try; a fixer that could not run is
//! reported with its reason instead of being mistaken for a no-op.
//! Intent documents
//! (`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`,
//! `Cargo.toml`) are never staged, never mounted writable and never
//! published here; a failure that can only be fixed by changing intent
//! is a component-level task, not a project-wide fix.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;

use super::{
    TaskContext, checked_execution_approval, quality_fix, read_queue, task_verification_policy,
    workspace_run_components,
};
use crate::{
    KvistError, Result,
    config::ProjectConfig,
    context,
    sandbox::TaskSource,
    task_queue::TaskStatus,
};

/// The three stages, in the order a user experiences them: lint first
/// (it is the cheapest and its `--fix` output is the most likely to
/// require reformatting), then build, then tests.
const STAGES: [&str; 3] = ["lint", "build", "test"];

/// Maximum fixer passes per stage. A fixer that makes no progress
/// must not loop forever.
const MAX_FIX_ROUNDS: usize = 3;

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
    fn green(stage: &'static str, cached: bool, fixes_applied: usize, changed: Vec<String>) -> Self {
        Self {
            stage,
            passed: true,
            cached,
            fixes_applied,
            changed,
            detail: String::new(),
        }
    }

    fn failed(stage: &'static str, fixes_applied: usize, changed: Vec<String>, detail: String) -> Self {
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

    /// Human-readable Markdown form.
    pub(crate) fn to_markdown(&self) -> String {
        let mut parts = Vec::new();
        parts.push(format!(
            "# Project verification\n\n`kvist verify{}` against `{}`.",
            if self.fix { " --fix" } else { "" },
            self.project_dir.display()
        ));
        for stage in &self.stages {
            let status = if stage.passed {
                if stage.cached {
                    "passed (cached — inputs unchanged since the last green check)"
                } else {
                    "passed"
                }
            } else {
                "FAILED"
            };
            let mut line = format!("## {}\n\n{status}.", stage.stage);
            if stage.fixes_applied > 0 {
                line.push_str(&format!(
                    "\n\n{} automatic fix pass(es) applied.",
                    stage.fixes_applied
                ));
            }
            if !stage.changed.is_empty() {
                line.push_str("\n\nChanged:\n\n");
                for path in &stage.changed {
                    line.push_str(&format!("- `{path}`\n"));
                }
            }
            if !stage.detail.is_empty() {
                line.push_str(&format!("\n\n```\n{}\n```", stage.detail));
            }
            parts.push(line);
        }
        parts.push(format!(
            "Validated without change: {count} completed task(s) in components \
             whose inputs are unchanged since this check ran green. Expedite \
             these first before starting new development.",
            count = self.validated_without_change
        ));
        if !self.green() {
            parts.push(format!("## Next step\n\n{}", self.guidance));
        }
        parts.join("\n\n")
    }
}

/// Run the whole-project verification. With `fix`, apply the project's
/// own lint/fmt tools (clippy first, then fmt) in one project-wide
/// staged pass before each recheck; never schedule model work.
pub(crate) fn run(project: &context::ProjectContext, fix: bool) -> Result<VerifyReport> {
    let project_dir = project.project_dir.clone();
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
            reason: "`kvist verify` requires a Rust workspace (a `Cargo.toml` at the project root)".to_owned(),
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

    let (approval, runner) = checked_execution_approval(&project_dir, &config)?;
    let sandbox_config = config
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

    let mut stages = Vec::new();
    for stage in STAGES {
        stages.push(run_stage(
            &config,
            &project_dir,
            &admission,
            stage,
            timeout,
            output_limit,
            &mut cache,
            source,
            &cancellation,
            fix,
            &contexts,
        )?);
    }

    // Only a fully green run is evidence about tasks. A stage that was
    // cached is itself proof that its tracked inputs are unchanged
    // since the last green check; a stage that just ran green proves
    // the current inputs. Either way, completed tasks in components
    // whose inputs did not change need no further work.
    let validated_without_change = if stages.iter().all(|stage| stage.passed) {
        count_completed_tasks(&contexts)
    } else {
        0
    };

    let guidance = if stages.iter().all(|stage| stage.passed) {
        String::new()
    } else {
        let failed: Vec<&'static str> = stages
            .iter()
            .filter(|stage| !stage.passed)
            .map(|stage| stage.stage)
            .collect();
        format!(
            "Workspace verification failed at: {}. Run `kvist verify --fix` to \
             re-apply the lint and format tools, then investigate the remaining \
             diagnostics. Do not start new development on top of a red \
             workspace; the failing stage is the next work. A failure that can \
             only be fixed by changing intent (REQUIREMENTS.md, CONTRACT.md, \
             DESIGN.md) needs a component task, not a project-wide fix.",
            failed.join(", ")
        )
    };

    Ok(VerifyReport {
        project_dir,
        fix,
        stages,
        validated_without_change,
        guidance,
    })
}

fn is_rust_project(project_dir: &Path) -> bool {
    project_dir.join("Cargo.toml").is_file()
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
    config.sandbox.as_ref().ok_or_else(|| {
        KvistError::UnapprovedExecutionPolicy {
            reason: "sandbox configuration is absent".to_owned(),
        }
    })
}

#[allow(clippy::too_many_arguments)]
fn run_stage(
    config: &ProjectConfig,
    project_dir: &Path,
    admission: &crate::vendor_command::ProtectedCargoAdmission<'_>,
    stage: &'static str,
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
    // Lint tries clippy `--fix` first, then `cargo fmt`; build and
    // test have no safe automatic fix.
    let mut tried: Vec<crate::sandbox::quality::QualityFix> = Vec::new();

    loop {
        let outcome = crate::sandbox::check_rust_workspace_stage(
            sandbox_config(config)?,
            project_dir,
            *admission,
            stage,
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

/// The next automatic fix for a stage, in order. Lint runs clippy
/// `--fix` first, then `cargo fmt` — the reformat likely needed
/// afterwards. Build and tests have no safe automatic fix, and tests
/// are never edited by the fixer.
fn next_fix_for(
    stage: &str,
    tried: &[crate::sandbox::quality::QualityFix],
) -> Option<crate::sandbox::quality::QualityFix> {
    use crate::sandbox::quality::QualityFix;
    if stage != "lint" {
        return None;
    }
    if !tried.contains(&QualityFix::Clippy) {
        return Some(QualityFix::Clippy);
    }
    if !tried.contains(&QualityFix::Rustfmt) {
        return Some(QualityFix::Rustfmt);
    }
    None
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
        format!("{}…", &text[..MAX])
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
    if project_dir.join("Cargo.toml").is_file() {
        for sub in ["src", "tests"] {
            let root = PathBuf::from(sub);
            if project_dir.join(sub).is_dir() && seen.insert(root.clone()) {
                roots.push(root);
            }
        }
    }
    roots.sort();
    roots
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
    let attempt = crate::sandbox::quality::run(
        fix,
        sandbox_config(config)?,
        project_dir,
        *admission,
        source,
        &roots,
        crate::sandbox::ExecutionOptions {
            timeout: Some(Duration::from_secs(policy.timeout_seconds)),
            output_limit: Some(policy.max_output_bytes),
            live_stdout: None,
        },
        cancellation,
        true,
    )?;
    let edits = match attempt {
        crate::sandbox::quality::FixAttempt::Unavailable(reason) => {
            return Ok(FixOutcome::failed(format!(
                "the {} fixer could not run: {reason}; the stage was left as observed",
                fix.command()
            )));
        }
        crate::sandbox::quality::FixAttempt::Ran(_, edits) => match edits {
            Ok(edits) => edits,
            Err(reason) => {
                return Ok(FixOutcome::failed(format!(
                    "the {} fixer produced edits that could not be trusted: {reason}",
                    fix.command()
                )));
            }
        },
    };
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
    fn build_and_test_have_no_automatic_fix() {
        assert_eq!(next_fix_for("build", &[]), None);
        assert_eq!(next_fix_for("test", &[]), None);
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
        std::fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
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
    fn green_report_counts_only_when_all_stages_pass() {
        let green = VerifyReport {
            project_dir: PathBuf::from("/project"),
            fix: false,
            stages: vec![
                StageOutcome::green("lint", true, 0, vec![]),
                StageOutcome::green("build", false, 0, vec![]),
                StageOutcome::green("test", false, 0, vec![]),
            ],
            validated_without_change: 4,
            guidance: String::new(),
        };
        assert!(green.green());
        assert_eq!(green.to_json()["status"], "success");
        assert_eq!(green.to_json()["validated_without_change"], 4);

        let red = VerifyReport {
            stages: vec![
                StageOutcome::green("lint", false, 0, vec![]),
                StageOutcome::failed("build", 0, vec![], "error".to_owned()),
                StageOutcome::green("test", false, 0, vec![]),
            ],
            ..green.clone()
        };
        assert!(!red.green());
        assert_eq!(red.to_json()["status"], "error");
        assert!(red.to_markdown().contains("FAILED"));
    }
}
