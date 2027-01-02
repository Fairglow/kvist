use std::path::Path;

use super::{TestSelection, WorkspaceChecks, sandbox_config, task_verification_policy};
use crate::sandbox::{self, ExecutionOptions, ExecutionRequest, ExecutionResult};
use crate::{KvistError, Result, config::TestPolicy};

pub(super) enum Lane {
    Cargo,
    Offline { command: Option<Vec<String>> },
    Approved(Vec<String>),
}

impl Lane {
    pub(super) fn select(
        project: &Path,
        policy: &TestPolicy,
        tests: TestSelection,
    ) -> Result<Self> {
        if project.join("Cargo.toml").is_file() {
            return Ok(Self::Cargo);
        }
        if tests != TestSelection::Both {
            return Err(KvistError::AgentEvidenceFailed {
                reason: "this verification lane cannot select unit or integration tests separately; use `--tests both`".into(),
            });
        }
        let approved = || {
            let argv: Vec<_> = crate::task_commands::find_test_command(Path::new("."), policy)
                .unwrap_or_default()
                .split_whitespace()
                .map(str::to_owned)
                .collect();
            if argv.is_empty() {
                return Err(KvistError::MissingTestCommand {
                    component: ".".into(),
                });
            }
            Ok(argv)
        };
        match crate::language_vendoring::detect_language_strategy(project) {
            Ok(strategy) => Ok(Self::Offline {
                command: matches!(strategy.id(), "c" | "c-vcpkg")
                    .then(approved)
                    .transpose()?,
            }),
            Err(_) => Ok(Self::Approved(approved()?)),
        }
    }

    pub(super) fn stages(&self) -> &[&'static str] {
        match self {
            Self::Cargo => &super::STAGES,
            _ => &["test"],
        }
    }

    pub(super) fn check(
        &self,
        checks: &WorkspaceChecks<'_>,
        source: &Path,
        edits: &[sandbox::quality::FixEdit],
        options: ExecutionOptions,
    ) -> Result<ExecutionResult> {
        let project = checks.source.project_dir;
        let config = sandbox_config(checks.config)?;
        let private = tempfile::tempdir().map_err(|source| KvistError::Io {
            operation: "create private project verification tree",
            path: project.to_owned(),
            source,
        })?;
        let candidate = private.path().join("project");
        sandbox::quality::stage_workspace(source, &candidate, edits)?;
        let result = match self {
            Self::Cargo => Err(KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: "Cargo checks require the closed Cargo projection".into(),
            }),
            Self::Offline { command } => crate::language_verification::run_offline_workspace_check(
                config,
                project,
                &candidate,
                checks.admission,
                command.clone(),
                options,
                checks.cancellation,
            ),
            Self::Approved(argv) => {
                let (program, arguments) =
                    argv.split_first()
                        .ok_or_else(|| KvistError::MissingTestCommand {
                            component: ".".into(),
                        })?;
                let policy = task_verification_policy(checks.config)?;
                let scratch = private.path().join("scratch");
                std::fs::create_dir(&scratch).map_err(|source| KvistError::Io {
                    operation: "create private verification scratch",
                    path: scratch.clone(),
                    source,
                })?;
                sandbox::execute_with_cancellation(
                    config,
                    ExecutionRequest {
                        project_root: project,
                        vcs_selection: checks.config.vcs,
                        component_dir: &candidate,
                        phase: sandbox::ExecutionPhase::Verification,
                        program,
                        arguments,
                        environment: sandbox::allowed_environment(
                            config,
                            Some(&policy.environment_allowlist),
                        ),
                        read_only_mounts: &[],
                        scratch_host_dir: Some(&scratch),
                        backend: checks.admission.backend,
                        policy_identity: checks.admission.policy_identity,
                    },
                    options,
                    checks.admission.runner,
                    checks.cancellation,
                )
            }
        }?;
        if result.cancelled || sav::take_interrupted() {
            return Err(KvistError::Sav(sav::Error::Cancelled));
        }
        if result.timed_out
            || result.output_limit_exceeded
            || result.process_limit_exceeded()
            || result
                .output
                .status
                .code()
                .is_none_or(|code| !matches!(code, 0 | 1 | 4..=124))
        {
            return Err(KvistError::SandboxUnavailable {
                runner: config.runner.clone(),
                reason: format!(
                    "project test command returned no verdict ({}): {}",
                    result.output.status,
                    super::stage_detail(&result)
                ),
            });
        }
        Ok(result)
    }
}
