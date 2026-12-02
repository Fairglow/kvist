//! Bounded operational evidence; classifications never authorize tool replay.

use super::{Error, ToolOutcome};
use serde::Serialize;

/// The explicit allowance which stopped work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BudgetResource {
    WallTime,
    ModelTokens,
    Turns,
    ModelAttempts,
    Context,
}

/// The first observed reason for ending a native prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", content = "resource", rename_all = "snake_case")]
pub enum StopReason {
    Completed,
    NoWork,
    Cancelled,
    Limit(BudgetResource),
    Stalled,
    Failed,
    /// The model request failed and its turn retry policy is finished.
    ModelFailed,
    /// Guidance required: recovery budget exhausted but work remains.
    GuidanceRequired,
}

/// Stable failure domains, separate from a process's untrusted output.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ToolFailureCategory {
    InvalidRequest,
    Denied,
    Prerequisite,
    Timeout,
    OutputLimit,
    Cancelled,
    ProcessExit,
    Unobserved,
    Stalled,
}

/// What failure evidence establishes about possible effects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectCertainty {
    NotExecuted,
    MayHaveEffects,
}

/// Suggested recovery, never permission to retry or broaden authority.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RecoveryAction {
    ReviseRequest,
    InspectState,
    FixPrerequisite,
    ReduceOutput,
    ReviewLimits,
    StopAndReconcile,
}

/// Printable failure evidence and a safe next action.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ToolFailure {
    pub category: ToolFailureCategory,
    pub effects: EffectCertainty,
    pub message: String,
    pub recovery: RecoveryAction,
    pub next_step: String,
}

impl ToolFailure {
    /// Describes an explicit refusal before dispatch.
    pub fn not_executed(category: ToolFailureCategory, message: &str) -> Self {
        let mut failure = Self::new(category, EffectCertainty::NotExecuted, message);
        failure.next_step = format!("Not executed; {}", failure.next_step);
        failure
    }

    /// Classifies observed failure flags without guessing OOM or rollback.
    pub fn from_outcome(outcome: &ToolOutcome) -> Option<Self> {
        if !outcome.failed() {
            return None;
        }
        let (category, cause) = if outcome.cancelled {
            (
                ToolFailureCategory::Cancelled,
                "tool execution cancelled".into(),
            )
        } else if outcome.timed_out {
            (
                ToolFailureCategory::Timeout,
                "tool wall-time limit reached".into(),
            )
        } else if outcome.output_limit_exceeded {
            (
                ToolFailureCategory::OutputLimit,
                "tool output limit reached".into(),
            )
        } else if !outcome.exited || outcome.status.is_none() {
            (
                ToolFailureCategory::Unobserved,
                "tool did not report an exit status".into(),
            )
        } else {
            (
                ToolFailureCategory::ProcessExit,
                format!("tool exited unsuccessfully (status {:?})", outcome.status),
            )
        };
        let detail = if outcome.stderr.is_empty() {
            outcome.output_text(4096)
        } else {
            outcome.error_text(4096)
        };
        Some(Self::new(
            category,
            EffectCertainty::MayHaveEffects,
            &format!("{cause}: {detail}"),
        ))
    }

    /// Host errors are uncertain unless their domain explicitly rejects dispatch.
    pub fn from_error(error: &Error) -> Self {
        match error {
            Error::Cancelled => Self::new(
                ToolFailureCategory::Cancelled,
                EffectCertainty::MayHaveEffects,
                &error.describe(),
            ),
            Error::ToolPolicy { .. } => {
                Self::not_executed(ToolFailureCategory::Denied, &error.describe())
            }
            Error::ToolRender { .. } => {
                Self::not_executed(ToolFailureCategory::InvalidRequest, &error.describe())
            }
            Error::ToolPrerequisite { .. } => {
                Self::not_executed(ToolFailureCategory::Prerequisite, &error.describe())
            }
            _ => Self::new(
                ToolFailureCategory::Unobserved,
                EffectCertainty::MayHaveEffects,
                &error.describe(),
            ),
        }
    }

    /// Bounded readable form suitable for a host's redacted operational notice.
    pub fn describe(&self) -> String {
        format!(
            "{:?} / {:?}: {}\nNext: {}",
            self.category, self.effects, self.message, self.next_step
        )
    }

    fn new(category: ToolFailureCategory, effects: EffectCertainty, message: &str) -> Self {
        let (recovery, next_step) = match category {
            ToolFailureCategory::InvalidRequest => (
                RecoveryAction::ReviseRequest,
                "correct the arguments using the tool contract; do not repeat the unchanged request.",
            ),
            ToolFailureCategory::Denied => (
                RecoveryAction::ReviseRequest,
                "choose an action within the existing grant; additional authority requires human approval.",
            ),
            ToolFailureCategory::Prerequisite => (
                RecoveryAction::FixPrerequisite,
                "restore the approved local prerequisite; do not download resources or broaden grants automatically.",
            ),
            ToolFailureCategory::Timeout => (
                RecoveryAction::ReviewLimits,
                "reconcile possible partial effects, then narrow the work or review the configured wall-time limit.",
            ),
            ToolFailureCategory::OutputLimit => (
                RecoveryAction::ReduceOutput,
                "reconcile possible partial effects and request narrower output within the existing capture limit.",
            ),
            ToolFailureCategory::Cancelled | ToolFailureCategory::Unobserved => (
                RecoveryAction::StopAndReconcile,
                "stop and reconcile possible effects before a human-approved new action; never blindly replay. Missing status does not establish OOM.",
            ),
            ToolFailureCategory::ProcessExit | ToolFailureCategory::Stalled => (
                RecoveryAction::InspectState,
                "inspect the diagnostics and current state, then choose a materially different supported action; do not blindly replay.",
            ),
        };
        Self {
            category,
            effects,
            message: printable(message),
            recovery,
            next_step: next_step.into(),
        }
    }
}

fn printable(text: &str) -> String {
    let mut result = String::new();
    for ch in text.chars() {
        let piece = if ch.is_control() && ch != '\n' && ch != '\t' {
            ch.escape_default().to_string()
        } else {
            ch.to_string()
        };
        if result.len().saturating_add(piece.len()) > 4096 {
            break;
        }
        result.push_str(&piece);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host policy refusal is a typed, not-executed denial: the category is
    /// `Denied`, the effect certainty is `NotExecuted`, and the recovery action
    /// is `ReviseRequest`.
    #[test]
    fn policy_denial_is_not_executed() {
        let error = Error::ToolPolicy {
            tool: "write".into(),
            reason: "path outside workspace".into(),
        };
        let failure = ToolFailure::from_error(&error);
        assert_eq!(failure.category, ToolFailureCategory::Denied);
        assert_eq!(failure.effects, EffectCertainty::NotExecuted);
        assert_eq!(failure.recovery, RecoveryAction::ReviseRequest);
        assert!(failure.next_step.starts_with("Not executed;"));
        assert!(failure.message.contains("not permitted"));
    }

    /// A malformed or unrenderable tool intent is classified as an invalid
    /// request that was never executed, with a recovery action to revise the
    /// request.
    #[test]
    fn malformed_intent_is_invalid_request_not_executed() {
        let error = Error::ToolRender {
            tool: "run".into(),
            reason: "missing argv".into(),
        };
        let failure = ToolFailure::from_error(&error);
        assert_eq!(failure.category, ToolFailureCategory::InvalidRequest);
        assert_eq!(failure.effects, EffectCertainty::NotExecuted);
        assert_eq!(failure.recovery, RecoveryAction::ReviseRequest);
        assert!(failure.next_step.starts_with("Not executed;"));
    }

    /// A missing approved local prerequisite is a not-executed refusal with a
    /// recovery action to fix the prerequisite.
    #[test]
    fn prerequisite_failure_is_not_executed() {
        let error = Error::ToolPrerequisite {
            tool: "build".into(),
            reason: "toolchain not installed".into(),
        };
        let failure = ToolFailure::from_error(&error);
        assert_eq!(failure.category, ToolFailureCategory::Prerequisite);
        assert_eq!(failure.effects, EffectCertainty::NotExecuted);
        assert_eq!(failure.recovery, RecoveryAction::FixPrerequisite);
        assert!(failure.next_step.starts_with("Not executed;"));
    }

    /// An explicit cancellation is uncertain: the process may have partially
    /// executed, so the effect certainty is `MayHaveEffects` and the recovery
    /// action is `StopAndReconcile`.
    #[test]
    fn cancellation_is_may_have_effects() {
        let error = Error::Cancelled;
        let failure = ToolFailure::from_error(&error);
        assert_eq!(failure.category, ToolFailureCategory::Cancelled);
        assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
        assert_eq!(failure.recovery, RecoveryAction::StopAndReconcile);
    }

    /// An unknown host execution failure is uncertain: the effect certainty is
    /// `MayHaveEffects`, the category is `Unobserved`, and the recovery action
    /// is `StopAndReconcile`.
    #[test]
    fn unknown_host_error_is_unobserved_may_have_effects() {
        let error = Error::Host {
            reason: "runner exited unexpectedly".into(),
        };
        let failure = ToolFailure::from_error(&error);
        assert_eq!(failure.category, ToolFailureCategory::Unobserved);
        assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
        assert_eq!(failure.recovery, RecoveryAction::StopAndReconcile);
    }

    /// A successful outcome (exit 0, no flags) produces no failure.
    #[test]
    fn successful_outcome_has_no_failure() {
        let outcome = ToolOutcome {
            exited: true,
            status: Some(0),
            stdout: b"ok".to_vec(),
            stderr: Vec::new(),
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        };
        assert!(!outcome.failed());
        assert!(ToolFailure::from_outcome(&outcome).is_none());
    }

    /// A timed-out outcome is classified as a timeout with uncertain effects.
    #[test]
    fn timed_out_outcome_is_timeout_may_have_effects() {
        let outcome = ToolOutcome {
            exited: true,
            status: None,
            stdout: Vec::new(),
            stderr: b"partial".to_vec(),
            timed_out: true,
            output_limit_exceeded: false,
            cancelled: false,
        };
        let failure = ToolFailure::from_outcome(&outcome).expect("timed-out outcome must classify");
        assert_eq!(failure.category, ToolFailureCategory::Timeout);
        assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
        assert_eq!(failure.recovery, RecoveryAction::ReviewLimits);
        assert!(failure.message.contains("partial"));
    }

    /// An output-limit outcome is classified as an output limit with uncertain
    /// effects.
    #[test]
    fn output_limit_outcome_is_output_limit() {
        let outcome = ToolOutcome {
            exited: true,
            status: Some(0),
            stdout: vec![0u8; 2048],
            stderr: Vec::new(),
            timed_out: false,
            output_limit_exceeded: true,
            cancelled: false,
        };
        let failure =
            ToolFailure::from_outcome(&outcome).expect("output-limit outcome must classify");
        assert_eq!(failure.category, ToolFailureCategory::OutputLimit);
        assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
        assert_eq!(failure.recovery, RecoveryAction::ReduceOutput);
    }

    /// A nonzero exit status is classified as a process exit with uncertain
    /// effects.
    #[test]
    fn nonzero_exit_is_process_exit() {
        let outcome = ToolOutcome {
            exited: true,
            status: Some(1),
            stdout: Vec::new(),
            stderr: b"segfault".to_vec(),
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        };
        let failure = ToolFailure::from_outcome(&outcome).expect("nonzero exit must classify");
        assert_eq!(failure.category, ToolFailureCategory::ProcessExit);
        assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
        assert_eq!(failure.recovery, RecoveryAction::InspectState);
        assert!(failure.message.contains("segfault"));
    }

    /// A missing exit status (the process did not report one) is classified as
    /// unobserved with uncertain effects.
    #[test]
    fn missing_exit_status_is_unobserved() {
        let outcome = ToolOutcome {
            exited: false,
            status: None,
            stdout: Vec::new(),
            stderr: Vec::new(),
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: false,
        };
        let failure = ToolFailure::from_outcome(&outcome).expect("missing status must classify");
        assert_eq!(failure.category, ToolFailureCategory::Unobserved);
        assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
        assert_eq!(failure.recovery, RecoveryAction::StopAndReconcile);
    }

    /// A cancelled outcome (the caller requested cancellation) is classified as
    /// cancelled with uncertain effects.
    #[test]
    fn cancelled_outcome_is_cancelled_may_have_effects() {
        let outcome = ToolOutcome {
            exited: true,
            status: Some(0),
            stdout: Vec::new(),
            stderr: Vec::new(),
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: true,
        };
        let failure = ToolFailure::from_outcome(&outcome).expect("cancelled outcome must classify");
        assert_eq!(failure.category, ToolFailureCategory::Cancelled);
        assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
        assert_eq!(failure.recovery, RecoveryAction::StopAndReconcile);
    }

    /// A rejected outcome (policy denial or pre-dispatch failure) reports the
    /// reason in stderr and is not reported as exited.
    #[test]
    fn rejected_outcome_carries_reason_and_is_not_exited() {
        let outcome = ToolOutcome::rejected_with("path outside workspace");
        assert!(!outcome.exited);
        assert!(outcome.status.is_none());
        assert!(outcome.failed());
        assert_eq!(outcome.error_text(4096), "path outside workspace");
        assert!(outcome.stdout.is_empty());
    }
}
