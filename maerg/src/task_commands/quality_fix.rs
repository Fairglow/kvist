use super::*;
use crate::sandbox::quality::{FixAttempt, QualityFix};
use std::os::{fd::AsRawFd, unix::fs::MetadataExt};

pub(super) const APPLIED: &str = "quality-fix-applied";
pub(super) const OBSERVED: &str = "quality-fix-observed";

pub(super) struct FixContext<'a> {
    pub attempt: &'a agent_outcome::AgentAttempt<'a>,
    pub config: &'a crate::config::ProjectConfig,
    pub sandbox: &'a crate::config::SandboxConfig,
    pub probe: &'a crate::sandbox::SandboxProbe,
    pub policy_identity: &'a str,
    pub write_scope: &'a [AttemptWriteScope],
    /// Mechanical mode: the fixer stages the owning component's
    /// `src/` and `tests/` (not only this attempt's write scope)
    /// and may apply machine edits anywhere in them. Only
    /// mechanical fixers (`clippy --fix`, `cargo fmt`) may run
    /// in this mode, and only for lint-only failures, so the
    /// edits can never change behaviour. This is what stops a
    /// pre-existing lint defect in a file this phase may not
    /// edit from blocking every task in the component.
    pub mechanical: bool,
}

pub(super) enum Outcome {
    Applied,
    Unavailable(String),
    Observed(VerificationResult),
}

impl FixContext<'_> {
    pub(super) fn run(
        &self,
        fix: QualityFix,
        scopes: &Value,
        sequence: &mut crate::agent::AuthoringSequence,
    ) -> Result<Outcome> {
        let attempt = self.attempt;
        let source = attempt.source;
        let project = &attempt.context.project_dir;
        let (approval, runner) = checked_execution_approval(project, self.config)?;
        let backend = approval.backend();
        if approval.approval_digest != self.policy_identity
            || runner.digest != self.probe.runner_digest
            || backend != self.probe.backend
        {
            return Err(KvistError::UnapprovedExecutionPolicy {
                reason: "quality repair approval or sandbox identity changed after dispatch".into(),
            });
        }
        let policy = task_verification_policy(self.config)?;
        sequence.check_cancellation()?;
        let command = fix.command();
        let timeout = std::time::Duration::from_secs(policy.timeout_seconds);
        let timeout = sequence
            .remaining_wall_time()
            .map_or(timeout, |left| left.min(timeout));
        if timeout.is_zero() {
            return self.unavailable(&command, "the task has no time remaining for repair");
        }
        require_current_verification_scopes(source, scopes)?;
        blad::diagnostic!("Trying automatic quality repair: {command}");
        // Mechanical fixes stage the owning component's `src/`
        // and `tests/` so a lint defect in a file outside this
        // attempt's write scope can still be repaired; ordinary
        // fixes stay pinned to the attempt's approved scope. The
        // flat public-contract suite (`tests/<component>/` at the
        // project root) is the write scope of every contract-test
        // phase, so it is staged too: without it, `cargo fmt`
        // staged only `src/`/`tests/` and reported no writable
        // files, and a formatting-only failure in the suite
        // blocked the task instead of being repaired.
        let roots: Vec<PathBuf> = if self.mechanical {
            let mut roots: Vec<PathBuf> = ["src", "tests"]
                .iter()
                .filter_map(|sub| {
                    let root = source.component_dir.join(sub);
                    root.is_dir().then(|| {
                        root.strip_prefix(source.project_dir)
                            .map(PathBuf::from)
                            .unwrap_or_else(|_| PathBuf::from(sub))
                    })
                })
                .collect();
            if let Ok(Some(suite)) =
                crate::contract_tests::root(source.project_dir, source.component_dir)
                && suite.is_dir()
                && let Ok(relative) = suite.strip_prefix(source.project_dir)
            {
                let relative = PathBuf::from(relative);
                if !roots.contains(&relative) {
                    roots.push(relative);
                }
            }
            roots
        } else {
            self.write_scope
                .iter()
                .map(|scope| PathBuf::from(&scope.path))
                .collect()
        };
        let root_refs: Vec<&Path> = roots.iter().map(PathBuf::as_path).collect();
        let output = crate::sandbox::quality::run(
            fix,
            self.sandbox,
            project,
            crate::vendor_command::ProtectedCargoAdmission {
                vcs: self.config.vcs,
                runner: &runner,
                backend: &backend,
                policy_identity: self.policy_identity,
            },
            source,
            &root_refs,
            crate::sandbox::ExecutionOptions {
                timeout: Some(timeout),
                output_limit: Some(policy.max_output_bytes),
                live_stdout: None,
            },
            sequence.cancellation(),
            false,
        )?;
        require_current_verification_scopes(source, scopes)?;
        let (output, edits) = match output {
            FixAttempt::Unavailable(reason) => return self.unavailable(&command, &reason),
            FixAttempt::Ran(output, edits) => (output, edits),
        };
        let result = finalize_verification(
            None,
            attempt.task_id,
            &command,
            &output,
            policy,
            self.config,
            None,
        )?;
        self.record(
            OBSERVED,
            &command,
            serde_json::json!({
                "exit_code": result.exit_code,
                "success": result.success,
                "timed_out": result.timed_out,
                "output_limit_exceeded": result.output_limit_exceeded,
                "process_limit_exceeded": result.process_limit_exceeded,
                "cancelled": result.cancelled,
                "stdout": repair::failure_excerpt(result.stdout.clone(), &[], 4096),
                "stderr": repair::failure_excerpt(result.stderr.clone(), &[], 4096),
            }),
        )?;
        sequence.check_cancellation()?;
        if !result.success {
            if !result.timed_out
                && !result.output_limit_exceeded
                && !agent_outcome::reconciled_verification_failure(&result)
            {
                return Err(KvistError::SandboxUnavailable {
                    runner: self.sandbox.runner.clone(),
                    reason: agent_outcome::verification_cause(&result, attempt.redactions),
                });
            }
            return Ok(Outcome::Observed(result));
        }
        let edits = match edits {
            Ok(edits) if edits.is_empty() => return Ok(Outcome::Observed(result)),
            Ok(edits) => edits,
            Err(reason) => return self.unavailable(&command, &reason),
        };
        if sequence
            .remaining_wall_time()
            .is_some_and(|left| left.is_zero())
        {
            return self.unavailable(&command, "the task deadline expired before applying fixes");
        }
        attempt.lock.revalidate()?;
        let project = source
            .project_dir
            .canonicalize()
            .map_err(|source_error| KvistError::Io {
                operation: "resolve repair source workspace",
                path: source.project_dir.to_owned(),
                source: source_error,
            })?;
        let mut paths = Vec::with_capacity(edits.len());
        let projected = source.project_dir != attempt.context.project_dir;
        for edit in edits {
            sequence.check_cancellation()?;
            let destination = project.join(&edit.relative_path);
            let path = edit.relative_path.to_str().filter(|_| {
                roots.iter().any(|root| {
                    edit.relative_path
                        .strip_prefix(root)
                        .is_ok_and(|path| !path.as_os_str().is_empty())
                })
            });
            let Some(path) = path else {
                return Err(KvistError::AgentEvidenceFailed {
                    reason: if self.mechanical {
                        "automatic mechanical repair candidate is outside the owning component's src/ and tests/".into()
                    } else {
                        "automatic repair candidate is outside the approved write scope".into()
                    },
                });
            };
            if projected
                && !sequence.projected_revisions.contains_key(path)
                && sequence.projected_revisions.len() >= MAX_SCOPE_ENTRIES
            {
                return Err(KvistError::AgentEvidenceFailed {
                    reason: "automatic repair exceeds the shelf entry bound".into(),
                });
            }
            publish(&destination, &edit)?;
            if projected {
                sequence.projected_revisions.insert(
                    path.to_owned(),
                    hex::encode(Sha256::digest(edit.contents.as_bytes())),
                );
            }
            paths.push(path.to_owned());
        }
        self.record(APPLIED, &command, serde_json::json!({"paths":paths}))?;
        Ok(Outcome::Applied)
    }

    fn unavailable(&self, command: &str, reason: &str) -> Result<Outcome> {
        let reason = redact_bounded(reason.to_owned(), self.attempt.redactions, 4096);
        self.record(
            "quality-fix-unavailable",
            command,
            serde_json::json!({"reason":reason}),
        )?;
        Ok(Outcome::Unavailable(reason))
    }

    fn record(&self, phase: &str, command: &str, detail: Value) -> Result<()> {
        append_json_attempt(
            self.attempt.journal,
            &serde_json::json!({
                "schema_version": ATTEMPT_SCHEMA_VERSION,
                "phase": phase,
                "attempt_id": self.attempt.attempt_id,
                "task_id": self.attempt.task_id,
                "command": command,
                "detail": detail,
            }),
            "record automatic quality repair",
        )
    }
}

/// Publish one candidate edit only when the destination still matches
/// the digest the fixer observed, through a directory-pinned handle.
pub(super) fn publish(path: &Path, edit: &crate::sandbox::quality::FixEdit) -> Result<()> {
    let invalid_path = || KvistError::AgentEvidenceFailed {
        reason: "automatic repair path has no file or parent directory".into(),
    };
    let parent = path.parent().ok_or_else(invalid_path)?;
    let name = path.file_name().ok_or_else(invalid_path)?;
    let access_error = |source| KvistError::Io {
        operation: "check automatic repair destination directory",
        path: parent.to_owned(),
        source,
    };
    let directory = crate::file_io::open_directory_no_links(parent).map_err(access_error)?;
    let metadata = directory.metadata().map_err(access_error)?;
    let pinned_directory = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
    let pinned = pinned_directory.join(name);
    if let Some(digest) = &edit.original_digest {
        crate::file_io::replace_file_matching_digest(
            &pinned,
            &edit.contents,
            &format!("sha256:{digest}"),
            MAX_SCOPE_FILE_BYTES,
        )?;
    } else {
        use std::io::Write;
        use std::os::unix::fs::PermissionsExt;
        let create = || -> std::io::Result<()> {
            let mut staged = tempfile::NamedTempFile::new_in(&pinned_directory)?;
            staged
                .as_file()
                .set_permissions(std::fs::Permissions::from_mode(0o644))?;
            staged.write_all(edit.contents.as_bytes())?;
            staged.as_file().sync_all()?;
            staged
                .persist_noclobber(&pinned)
                .map_err(|error| error.error)?;
            directory.sync_all()
        };
        create().map_err(|source| KvistError::Io {
            operation: "publish new source only while the path is absent",
            path: path.to_owned(),
            source,
        })?;
    }
    let current = crate::file_io::open_directory_no_links(parent)
        .and_then(|directory| directory.metadata())
        .map_err(access_error)?;
    if (metadata.dev(), metadata.ino()) != (current.dev(), current.ino()) {
        return Err(KvistError::AgentEvidenceFailed {
            reason: "automatic repair directory moved during publication".into(),
        });
    }
    Ok(())
}
