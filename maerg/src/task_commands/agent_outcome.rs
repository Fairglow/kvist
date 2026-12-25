//! Shared durable dispositions for initial authoring and verification repair.

use super::*;
use crate::agent::AgentRunResult;

pub(super) struct AgentAttempt<'a> {
    pub context: &'a TaskContext,
    pub source: TaskSource<'a>,
    pub lock: &'a TaskLock,
    pub task_id: &'a str,
    pub item: &'a str,
    pub attempt_id: &'a str,
    pub journal: &'a Path,
    pub redactions: &'a [String],
}

impl AgentAttempt<'_> {
    pub fn record(
        &self,
        phase: &str,
        execution: Result<AgentRunResult>,
        prior_cause: Option<&str>,
        sequence: Option<&crate::agent::AuthoringSequence>,
        can_defer: bool,
        handoff: Option<&refinement::Handoff>,
    ) -> Result<AgentRunResult> {
        let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
        let (success, timed_out, output_limit_exceeded, stdout, stderr) = match &execution {
            Ok(run) => (
                run.success,
                run.timed_out,
                run.output_limit_exceeded,
                run.stdout.as_str(),
                run.stderr.clone(),
            ),
            Err(error) => {
                let model_error = match error {
                    KvistError::Sav(source)
                    | KvistError::AgentModelRequestFailed { source, .. } => Some(source),
                    _ => None,
                };
                (
                    false,
                    model_error.is_some_and(|source| {
                        matches!(
                            source,
                            sav::Error::ModelTransportTimedOut
                                | sav::Error::SlotAllocationTimedOut { .. }
                                | sav::Error::TtftTimedOut { .. }
                                | sav::Error::InterTokenCadenceTimedOut { .. }
                        )
                    }),
                    model_error.is_some_and(|source| {
                        matches!(source, sav::Error::ModelResponseLimitExceeded { .. })
                    }),
                    "",
                    error.to_string(),
                )
            }
        };
        let diagnostics = sequence.map(|sequence| {
            sequence.diagnostics(
                execution
                    .as_ref()
                    .err()
                    .map_or(sequence.last_stop, |error| match sequence.last_stop {
                        sav::runtime::StopReason::NoWork | sav::runtime::StopReason::Completed => {
                            crate::agent::error_stop(error)
                        }
                        frozen => frozen,
                    }),
            )
        });
        let diagnostic_text = diagnostics
            .as_ref()
            .map(|diagnostics| diagnostics.message());
        let stderr = if !success {
            match diagnostic_text {
                Some(diagnostic) => format!("{stderr}\n{diagnostic}"),
                None => stderr,
            }
        } else {
            stderr
        };
        let cancelled_review = matches!(&execution, Err(KvistError::ReviewCancelled { .. }));
        let capacity_rejected = matches!(&execution, Err(KvistError::AgentContextTooSmall { .. }));
        let authoring_fenced = phase == "agent-execution"
            && execution
                .as_ref()
                .err()
                .is_some_and(KvistError::is_authoring_pre_dispatch_failure);
        let cancelled = cancelled_review
            || sequence.is_some_and(|sequence| {
                sequence.cancellation().is_cancelled()
                    || sequence.last_stop == sav::runtime::StopReason::Cancelled
            })
            || execution.as_ref().err().is_some_and(|error| {
                crate::agent::error_stop(error) == sav::runtime::StopReason::Cancelled
            });
        let referral = handoff
            .filter(|_| !cancelled && sequence.is_some_and(|sequence| sequence.needs_refinement));
        let reason = self.cause(prior_cause, &stderr);
        // A wall-clock overrun deferring to the architect carries explicit
        // divide-and-conquer guidance: the task is too wide for the allotted
        // time, so the architect must divide it into smaller parts achievable
        // within the budget before the next attempt (operator-approved policy).
        let wall_time_overrun = execution.as_ref().is_ok_and(|run| run.timed_out)
            && sequence.is_some_and(|sequence| {
                sequence.last_stop
                    == sav::runtime::StopReason::Limit(sav::runtime::BudgetResource::WallTime)
            });
        let reason = if referral.is_some() {
            if wall_time_overrun {
                format!(
                    "Pending architect refinement: the attempt ran out of wall time, a clear indication this task is too wide for the allotted time; the architect MUST divide it into smaller parts each achievable within the budget (divide and conquer) before another attempt. {reason}"
                )
            } else {
                format!("Pending architect refinement. {reason}")
            }
        } else {
            reason
        };
        let refinement_token =
            referral.map(|handoff| handoff.token(phase, self.attempt_id, &reason));
        let refinement = referral.map(|handoff| {
            if handoff.guidance.is_none() {
                RefinementReferral::New
            } else {
                RefinementReferral::Repeated
            }
        });
        let deferred = referral.is_some()
            || cancelled_review
            || authoring_fenced && !cancelled
            || capacity_rejected && can_defer && !cancelled
            || can_defer
                && !cancelled
                && (execution
                    .as_ref()
                    .err()
                    .is_some_and(crate::agent::transient_model_failure)
                    || (sequence.is_some_and(|sequence| {
                        sequence.defer_malformed_reads
                            || sequence.last_stop
                                == sav::runtime::StopReason::Limit(
                                    sav::runtime::BudgetResource::Context,
                                )
                    }) && execution
                        .as_ref()
                        .is_ok_and(|run| !run.success && !run.halt_scheduling)));
        let log_path = execution
            .as_ref()
            .ok()
            .map(|run| run.log_path.as_path())
            .or(match &execution {
                Err(KvistError::ReviewCancelled { log }) => Some(log.as_path()),
                _ => None,
            })
            .or_else(|| sequence.and_then(|sequence| sequence.current_log_path.as_deref()));
        append_agent_execution(
            self.journal,
            AgentExecutionRecord {
                schema_version: ATTEMPT_SCHEMA_VERSION,
                attempt_id: self.attempt_id,
                phase: if cancelled_review {
                    "review-cancelled"
                } else {
                    phase
                },
                task_id: self.task_id,
                timestamp: &at,
                success,
                timed_out,
                output_limit_exceeded,
                stdout,
                stderr: &reason,
                cancelled,
                surfaced_decision: execution.as_ref().is_ok_and(|run| run.surfaced_decision),
                deferred,
                refinement_token: refinement_token.as_deref(),
                architect_guidance: handoff.and_then(|handoff| handoff.guidance.as_deref()),
                model_sequence: diagnostics.map(serde_json::to_value).transpose().map_err(
                    |error| KvistError::AgentEvidenceFailed {
                        reason: format!("cannot encode sequence diagnostics: {error}"),
                    },
                )?,
                log_path: log_path
                    .map(|path| redact_bounded(path.display().to_string(), self.redactions, 4096)),
            },
        )
        .map_err(|recording| {
            unresolved_run_error(
                self.context,
                self.task_id,
                self.attempt_id,
                &reason,
                &recording,
            )
        })?;
        match execution {
            _ if authoring_fenced && deferred => {
                self.disposition(TaskStatus::Pending, &reason)?;
                Err(KvistError::ContinuousComponentFenced {
                    source: Box::new(KvistError::TaskRunFailed {
                        task_id: self.task_id.to_owned(),
                        reason: format!(
                            "{reason}\nAttempt `{}` is reconciled to pending; no authoring write ran in this attempt.",
                            self.attempt_id
                        ),
                    }),
                })
            }
            _ if capacity_rejected && deferred && handoff.is_none() => {
                self.disposition(TaskStatus::Pending, &reason)?;
                Err(KvistError::TaskRunFailed {
                    task_id: self.task_id.to_owned(),
                    reason: format!(
                        "{reason}\nAttempt `{}` is reconciled to pending; scheduling stopped.",
                        self.attempt_id
                    ),
                })
            }
            _ if cancelled_review => {
                self.disposition(TaskStatus::Pending, &reason)?;
                Err(KvistError::TaskRunFailed {
                    task_id: self.task_id.to_owned(),
                    reason: format!(
                        "{reason}\nAttempt `{}` is reconciled to pending; scheduling stopped. Run the task again explicitly to retry.",
                        self.attempt_id
                    ),
                })
            }
            _ if cancelled => Err(self.interrupted(&reason, log_path)?),
            _ if deferred => {
                self.disposition(TaskStatus::Pending, &reason)?;
                Err(KvistError::TaskAttemptDeferred {
                    task_id: self.task_id.to_owned(),
                    reason,
                    refinement,
                })
            }
            Ok(run) => Ok(run),
            Err(ref error) => Err(self.block_with_disposition(
                &reason,
                log_path,
                can_defer
                    && !cancelled
                    && (matches!(error, KvistError::ProtectedDependencyUnsupported { .. })
                        || matches!(error, KvistError::ReviewVerificationHold { .. })
                        || crate::agent::isolated_model_failure(error)),
            )?),
        }
    }

    pub fn cause(&self, prior: Option<&str>, cause: &str) -> String {
        redact_bounded(
            match prior {
                Some(prior) => format!(
                    "{}\n\nEarlier verification and repair evidence:\n{}",
                    redact_bounded(
                        cause.to_owned(),
                        self.redactions,
                        MAX_VERIFICATION_EVIDENCE_BYTES / 2 - 64
                    ),
                    redact_bounded(
                        prior.to_owned(),
                        self.redactions,
                        MAX_VERIFICATION_EVIDENCE_BYTES / 2
                    )
                ),
                None => cause.to_owned(),
            },
            self.redactions,
            MAX_VERIFICATION_EVIDENCE_BYTES,
        )
    }

    pub fn block(&self, reason: &str, log: Option<&Path>) -> Result<KvistError> {
        self.block_with_disposition(reason, log, false)
    }

    pub fn block_authoring(
        &self,
        reason: &str,
        run: &AgentRunResult,
        sequence: Option<&crate::agent::AuthoringSequence>,
        continue_independent: bool,
    ) -> Result<KvistError> {
        if sequence.is_some_and(|sequence| sequence.cancellation().is_cancelled()) {
            return self.interrupted(reason, Some(&run.log_path));
        }
        self.block_with_disposition(
            reason,
            Some(&run.log_path),
            continue_independent && !run.halt_scheduling,
        )
    }

    pub fn block_verification(
        &self,
        reason: &str,
        log: &Path,
        result: &VerificationResult,
        continue_independent: bool,
    ) -> Result<KvistError> {
        if result.cancelled {
            return self.interrupted(reason, Some(log));
        }
        self.block_with_disposition(
            reason,
            Some(log),
            continue_independent && reconciled_verification_failure(result),
        )
    }

    pub fn interrupted(&self, cause: &str, log: Option<&Path>) -> Result<KvistError> {
        self.lock.revalidate()?;
        append_json_attempt(
            self.journal,
            &serde_json::json!({
                "schema_version": ATTEMPT_SCHEMA_VERSION,
                "phase": "attempt-cancelled",
                "attempt_id": self.attempt_id,
                "task_id": self.task_id,
                "reason": cause,
                "log_path": log.map(|path| redact_bounded(path.display().to_string(), self.redactions, 4096)),
            }),
            "record interrupted task",
        )
        .map_err(|recording| {
            unresolved_run_error(self.context, self.task_id, self.attempt_id, cause, &recording)
        })?;
        let component = decisions::component_argument(&self.context.component_path);
        Ok(KvistError::TaskRunCancelled {
            task_id: self.item.to_owned(),
            reason: format!(
                "Attempt `{}` remains in progress. No further work was scheduled; retained edits were not rolled back.\n{cause}\nInspect `kvist task log {component} {}` before previewing `kvist recover {component} task {}`.",
                self.attempt_id, self.item, self.item,
            ),
        })
    }

    fn block_with_disposition(
        &self,
        reason: &str,
        log: Option<&Path>,
        task_local: bool,
    ) -> Result<KvistError> {
        self.disposition(TaskStatus::Blocked, reason)?;
        Ok(blocked_run_error_with_disposition(
            self.context,
            self.task_id,
            self.attempt_id,
            reason,
            log,
            task_local,
        ))
    }

    fn disposition(&self, status: TaskStatus, reason: &str) -> Result<()> {
        let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
        transition_locked(
            self.context,
            self.lock,
            self.task_id,
            status,
            (status == TaskStatus::Blocked).then_some(reason),
            &at,
            Some(self.attempt_id),
        )
        .map_err(|recording| {
            unresolved_run_error(
                self.context,
                self.task_id,
                self.attempt_id,
                reason,
                &recording,
            )
        })?;
        Ok(())
    }

    pub fn digests(&self, prior: &str, log: &Path) -> Result<(String, String)> {
        match source_test_digests(self.source.component_dir) {
            Ok(digests) => Ok(digests),
            Err(error) => {
                let reason = self.cause(
                    Some(prior),
                    &format!("source/test digest evidence failed: {error}"),
                );
                Err(self.block(&reason, Some(log))?)
            }
        }
    }

    pub fn completion_boundary(
        &self,
        sequence: &crate::agent::AuthoringSequence,
        prior: &str,
        log: &Path,
    ) -> Result<()> {
        if let Err(error) = sequence.check_cancellation() {
            let reason = self.cause(
                Some(prior),
                &format!(
                    "aggregate sequence interrupted at final evidence boundary: {error}\n{}",
                    sequence
                        .diagnostics(crate::agent::error_stop(&error))
                        .message(),
                ),
            );
            return Err(self.interrupted(&reason, Some(log))?);
        }
        Ok(())
    }

    pub fn decision(&self, run: &AgentRunResult, kind: TaskKind) -> Result<String> {
        let evidence_dir = if kind.is_review() {
            self.context.component_dir.join(".kvist/continuous-reviews")
        } else {
            self.context
                .component_dir
                .join(".kvist/authoring/proposals")
        };
        // Policy (operator-approved): an "already implemented" pause does not
        // hold work back. When every surfaced decision declares the required
        // work already implemented and covered — with no proposed draft patch
        // and no applied behavior edit this run — the task is auto-closed to
        // pending with the proposal evidence retained, so the next scheduled
        // run verifies existing work and completes it without any human pause.
        // Genuine uncovered decisions (any patch, any applied edit, or a
        // decision not declaring existing implementation) still pause here.
        if !kind.is_review()
            && !run.surfaced_decisions.is_empty()
            && run.surfaced_decisions.iter().all(|decision| {
                decision.patch.is_none()
                    && decision.summary.contains("already implemented")
                    && decision.why.contains("already exists")
            })
        {
            // The task is still in-progress at this point, so the state
            // machine allows the direct in-progress -> completed close; the
            // attempt is fully recovered at completed, leaving no fence.
            let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
            transition_locked(
                self.context,
                self.lock,
                self.task_id,
                TaskStatus::Completed,
                None,
                &at,
                Some(self.attempt_id),
            )?;
            let component = decisions::component_argument(&self.context.component_path);
            return Ok(format!(
                "# Auto-closed with evidence: work already implemented\n\ntask `{}` surfaced a decision that every element of the required work already exists and no behavior edit is warranted; per the operator-approved auto-close policy the task was auto-closed to completed with the proposal evidence retained, and no human pause was held.\n\nRetained proposal evidence: {}.\nLogs written to: {}\nThis close is policy evidence, not acceptance of new work; if the evidence is disputed, disposition the attempt with `kvist recover {component}`.",
                self.item,
                evidence_dir.display(),
                run.log_path.display(),
            ));
        }
        let summary = attention::decision(
            self.context,
            self.task_id,
            self.attempt_id,
            &run.stdout,
            &evidence_dir,
            self.redactions,
            self.lock,
        )?;
        let reason = format!(
            "one or more impactful, uncovered decisions must be resolved before this task can continue. Human-readable summary: {}. Raw proposal evidence: {}.",
            summary.display(),
            evidence_dir.display(),
        );
        let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
        transition_locked(
            self.context,
            self.lock,
            self.task_id,
            TaskStatus::AwaitingDecision,
            Some(&reason),
            &at,
            Some(self.attempt_id),
        )?;
        let component = decisions::component_argument(&self.context.component_path);
        Ok(format!(
            "# Decision required\n\ntask `{}` paused and transitioned to awaiting-decision. Only this task and its dependents wait for the decision.\n\nHuman-readable summary: {}\n\nOpen this Markdown file for alternatives, recommendations and response instructions.\nRaw proposal evidence: {}.\nLogs written to: {}\nNext Step: use `kvist decision {component} show {}` to discuss and stage the complete resolution; inspect its exact approval command before applying.",
            self.item,
            summary.display(),
            evidence_dir.display(),
            run.log_path.display(),
            self.item,
        ))
    }
}

pub(super) fn source_test_digests(component: &Path) -> Result<(String, String)> {
    Ok((
        digest_path_tree(&component.join("src"))?,
        digest_path_tree(&component.join("tests"))?,
    ))
}

pub(super) fn verification_cause(result: &VerificationResult, redactions: &[String]) -> String {
    if result.process_limit_exceeded {
        return format!(
            "Galla ended `{}` after its {} process/thread limit was exceeded (exit {}). No compiler or test verdict was obtained.",
            result.command,
            galla::protocol::MAX_PROCESSES,
            galla::protocol::PROCESS_LIMIT_EXIT
        );
    }
    if result.nested_sandbox {
        return format!(
            "`{}` reported Galla's no-nesting refusal (exit {:?}). Protected tests already run inside Galla; this is not evidence that the native assertion ran.",
            result.command, result.exit_code
        );
    }
    // Decision-first summary: the verdict, what failed, and what to
    // do, before the captured output. A green stage that only
    // failed to observe named cases is reported as such, not as a
    // test failure.
    let mut summary = format!(
        "test-command verification failed{}. Command: '{}', Exit code: {:?}.",
        if result.timed_out { " (timed out)" } else { "" },
        result.command,
        result.exit_code
    );
    if named_case_observation_failure(result) {
        summary.push_str(&format!(
            " The stage exited 0; named cases not observed by this stage: [{}]. This is a gate-observation artifact, not a test failure: recover the task and rerun, or run the stage that can observe the cases.",
            result.named_unobserved.join(", ")
        ));
    } else if result.tests_failed {
        let failed = result
            .stdout
            .lines()
            .filter_map(|line| {
                line.strip_prefix("test ")
                    .and_then(|line| line.strip_suffix(" ... FAILED"))
            })
            .take(8)
            .collect::<Vec<_>>()
            .join(", ");
        if !failed.is_empty() {
            summary.push_str(&format!(" Failing test(s): {failed}."));
        }
    }
    format!(
        "{summary}\n---\nStdout:\n{}\n---\nStderr:\n{}",
        super::repair::failure_excerpt(result.stdout.clone(), redactions, 2800),
        super::repair::failure_excerpt(result.stderr.clone(), redactions, 2800),
    )
}

fn observed_nonzero_exit(result: &VerificationResult) -> bool {
    !result.success
        && !result.timed_out
        && !result.output_limit_exceeded
        && !result.cancelled
        && !result.process_limit_exceeded
        && result.exit_code.is_some_and(|code| code != 0)
}

/// Whether a failure is an exit-0 stage that only failed to observe
/// some named cases. Such a failure is a gate artifact, not a test
/// failure: the stage passed, it simply could not run the cases.
/// It must never hard-stop a continuous run.
pub(super) fn named_case_observation_failure(result: &VerificationResult) -> bool {
    !result.success
        && result.exit_code == Some(0)
        && !result.timed_out
        && !result.output_limit_exceeded
        && !result.cancelled
        && !result.process_limit_exceeded
        && !result.named_unobserved.is_empty()
}

pub(super) fn reconciled_verification_failure(result: &VerificationResult) -> bool {
    // An exit-0 stage that only failed to observe named cases is
    // reconciled: the stage itself passed, so independent work may
    // continue and the task can be recovered without a hard stop.
    if named_case_observation_failure(result) {
        return true;
    }
    // A typed process-limit termination is positive runner evidence, unlike
    // a bare runner exit code. Nested-test failures must still have a known exit.
    if result.process_limit_exceeded {
        return !result.success
            && !result.timed_out
            && !result.output_limit_exceeded
            && !result.cancelled;
    }
    // Galla uses 2 and 3 for runner failures; 126 and above can denote
    // shell launch failures or signals. Do not treat ambiguous exits as local.
    observed_nonzero_exit(result)
        && (matches!(result.exit_code, Some(1 | 4..=125))
            || (result.exit_code == Some(2)
                && crate::sandbox::quality::QualityFix::gofmt_source_error(
                    &result.command,
                    &result.stderr,
                )))
}

pub(super) fn repairable(result: &VerificationResult) -> bool {
    observed_nonzero_exit(result)
        && (!result.stdout.trim().is_empty() || !result.stderr.trim().is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_known_completed_verification_failure_authorizes_repair() {
        let result = VerificationResult {
            success: false,
            command: "fixture".into(),
            exit_code: Some(1),
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
            process_limit_exceeded: false,
            nested_sandbox: false,
            tests_failed: false,
            named_unobserved: Vec::new(),
            stdout: "failure diagnostics".into(),
            stderr: String::new(),
        };
        assert!(repairable(&result));
        assert!(reconciled_verification_failure(&result));
        for unsafe_outcome in [
            VerificationResult {
                cancelled: true,
                ..result.clone()
            },
            VerificationResult {
                timed_out: true,
                ..result.clone()
            },
            VerificationResult {
                output_limit_exceeded: true,
                ..result.clone()
            },
            VerificationResult {
                exit_code: None,
                ..result.clone()
            },
            VerificationResult {
                exit_code: Some(0),
                ..result.clone()
            },
            VerificationResult {
                success: true,
                ..result.clone()
            },
        ] {
            assert!(!repairable(&unsafe_outcome));
            assert!(!reconciled_verification_failure(&unsafe_outcome));
        }
        assert!(reconciled_verification_failure(&VerificationResult {
            nested_sandbox: true,
            ..result.clone()
        }));
        assert!(reconciled_verification_failure(&VerificationResult {
            process_limit_exceeded: true,
            exit_code: Some(3),
            ..result.clone()
        }));
        for ambiguous_code in [2, 3, 126, 127, 130] {
            assert!(!reconciled_verification_failure(&VerificationResult {
                exit_code: Some(ambiguous_code),
                ..result.clone()
            }));
        }
    }
}
