use std::collections::BTreeMap;

use sav::{
    CancellationToken,
    loop_detection::{RecoveryBudget, StreamLoopDetector, ToolLoopTracker},
    runtime::StopReason,
};

use super::{TokenBudget, TurnBudget, cancellation::SignalCancellation};
use crate::{Result, config::AgentProfile};

/// Unique task owner: verification may consume time, never renew model resources.
pub(crate) struct AuthoringSequence {
    wall: TurnBudget,
    pub(super) model_wall: TurnBudget,
    pub(super) tokens: TokenBudget,
    pub(super) recovery: RecoveryBudget,
    pub(super) tools: ToolLoopTracker,
    pub(super) generation: StreamLoopDetector,
    pub(super) cancellation: CancellationToken,
    pub(crate) last_stop: StopReason,
    pub(crate) current_log_path: Option<std::path::PathBuf>,
    pub(super) corrections_used: u8,
    pub(super) provider_grammar_corrected: bool,
    pub(super) read_argument_corrections: u8,
    pub(crate) dependency_sources: Option<crate::authoring::dependencies::DependencySources>,
    pub(crate) defer_malformed_reads: bool,
    pub(crate) needs_refinement: bool,
    pub(crate) allow_existing_verification: bool,
    pub(crate) refinement_guidance: Option<String>,
    pub(super) context_corrections: u8,
    pub(super) proposal_corrections: u8,
    pub(super) tool_interventions: u64,
    pub(crate) repairs_started: usize,
    pub(super) awaiting_decision: bool,
    pub(super) information_blocked: bool,
    pub(crate) projected_revisions: BTreeMap<String, String>,
    _signals: SignalCancellation,
}

#[derive(serde::Serialize)]
pub(crate) struct SequenceDiagnostics {
    pub elapsed_seconds: f64,
    pub remaining_seconds: Option<f64>,
    pub model_charge: u64,
    pub remaining_model_tokens: Option<u64>,
    accounting: super::accounting::Accounting,
    pub stop_reason: Option<StopReason>,
    pub disposition: &'static str,
    pub stall_corrections_used: u8,
    pub remaining_stall_corrections: u8,
    pub tool_interventions: u64,
    pub remaining_repair_rounds: usize,
    pub next_step: &'static str,
}

impl AuthoringSequence {
    pub(crate) fn new(profile: &AgentProfile) -> Result<Self> {
        Self::with_cancellation(profile, CancellationToken::new())
    }

    pub(crate) fn for_task(profile: &AgentProfile) -> Result<Self> {
        let mut sequence = Self::new(profile)?;
        sequence.model_wall.total = sequence
            .wall
            .total
            .map(|total| total - (total / 10).min(std::time::Duration::from_secs(300)));
        Ok(sequence)
    }

    pub(crate) fn with_cancellation(
        profile: &AgentProfile,
        cancellation: CancellationToken,
    ) -> Result<Self> {
        let wall =
            TurnBudget::with_limit(profile.timeout_seconds.map(std::time::Duration::from_secs));
        let signals = SignalCancellation::start(&cancellation)?;
        Ok(Self {
            model_wall: TurnBudget {
                started: wall.started,
                total: wall.total,
            },
            wall,
            tokens: TokenBudget::new(profile.token_limit),
            recovery: RecoveryBudget::default(),
            tools: ToolLoopTracker::default(),
            generation: StreamLoopDetector::default(),
            cancellation,
            last_stop: StopReason::NoWork,
            current_log_path: None,
            corrections_used: 0,
            provider_grammar_corrected: false,
            read_argument_corrections: 0,
            dependency_sources: None,
            defer_malformed_reads: false,
            needs_refinement: false,
            allow_existing_verification: false,
            refinement_guidance: None,
            context_corrections: 0,
            proposal_corrections: 0,
            tool_interventions: 0,
            repairs_started: 0,
            awaiting_decision: false,
            information_blocked: false,
            projected_revisions: BTreeMap::new(),
            _signals: signals,
        })
    }

    pub(crate) fn check_cancellation(&self) -> Result<()> {
        if self.cancellation.is_cancelled() {
            return Err(sav::runtime::Error::Cancelled.into());
        }
        Ok(())
    }

    pub(crate) fn check(&self) -> Result<()> {
        self.check_cancellation()?;
        if self.awaiting_decision {
            return Err(crate::KvistError::Runtime(sav::runtime::Error::InvalidModelTurn {
                reason: "retained decision requires human resolution; this sequence cannot schedule more work".into(),
            }));
        }
        if self.information_blocked {
            return Err(crate::KvistError::Runtime(
                sav::runtime::Error::InvalidModelTurn {
                    reason:
                        "a required input is unavailable; this sequence cannot schedule more work"
                            .into(),
                },
            ));
        }
        if self.wall.remaining().is_zero() {
            return Err(sav::runtime::Error::RunBudget {
                resource: sav::runtime::BudgetResource::WallTime,
                reason: "task deadline expired".into(),
            }
            .into());
        }
        self.tokens.check()
    }

    pub(super) fn check_model(&self) -> Result<()> {
        self.check()?;
        if self.model_wall.remaining().is_zero() {
            return Err(sav::runtime::Error::RunBudget {
                resource: sav::runtime::BudgetResource::WallTime,
                reason: "authoring reached the verification reserve".into(),
            }
            .into());
        }
        Ok(())
    }

    pub(crate) fn known_usage(&self) -> Option<sav::ModelUsage> {
        self.tokens.known_usage()
    }

    pub(crate) fn cancellation(&self) -> &CancellationToken {
        &self.cancellation
    }

    pub(crate) fn remaining_wall_time(&self) -> Option<std::time::Duration> {
        self.wall.remaining_limit()
    }

    pub(crate) fn diagnostics(&self, stop_reason: StopReason) -> SequenceDiagnostics {
        SequenceDiagnostics {
            elapsed_seconds: self.wall.started.elapsed().as_secs_f64(),
            remaining_seconds: self.wall.remaining_limit().map(|left| left.as_secs_f64()),
            model_charge: self.tokens.charge(),
            remaining_model_tokens: self.tokens.remaining(),
            accounting: self.tokens.accounting(),
            stop_reason: if self.awaiting_decision || self.information_blocked {
                None
            } else {
                Some(stop_reason)
            },
            disposition: if self.awaiting_decision {
                "awaiting_decision"
            } else if self.needs_refinement {
                "architect_refinement_requested"
            } else if self.information_blocked {
                "blocked_information"
            } else if stop_reason == StopReason::Completed {
                "authoring_completed"
            } else {
                "stopped"
            },
            stall_corrections_used: self.corrections_used,
            remaining_stall_corrections: 2u8.saturating_sub(self.corrections_used),
            tool_interventions: self.tool_interventions,
            remaining_repair_rounds: 4usize.saturating_sub(self.repairs_started),
            next_step: if self.awaiting_decision {
                "Resolve the retained decision through the human decision workflow; do not continue authoring or verification automatically."
            } else if self.needs_refinement {
                "Request scoped architect guidance before another developer attempt."
            } else if self.information_blocked {
                "Provide the recorded input within the existing broker scope and retry explicitly."
            } else if stop_reason == StopReason::Completed {
                "Inspect retained changes and verification evidence; execution success is not human acceptance."
            } else {
                "Inspect retained verification, effects and decisions; reconcile uncertain state before an explicitly approved new attempt. Review configured limits only with human approval."
            },
        }
    }
}

impl SequenceDiagnostics {
    pub(crate) fn message(&self) -> String {
        format!(
            "Authoring sequence: elapsed {:.2}s; remaining {}; model charge {} tokens; remaining model allowance {:?}; generation corrections {}/2 used ({} remaining); tool steering {} interventions; repair rounds {} remaining; stop {:?}. Next step: {}",
            self.elapsed_seconds,
            self.remaining_seconds
                .map_or_else(|| "not configured".into(), |left| format!("{left:.2}s")),
            self.model_charge,
            self.remaining_model_tokens,
            self.stall_corrections_used,
            self.remaining_stall_corrections,
            self.tool_interventions,
            self.remaining_repair_rounds,
            self.stop_reason,
            self.next_step,
        )
    }
}

pub(crate) fn error_stop(error: &crate::KvistError) -> StopReason {
    use sav::runtime::BudgetResource;
    match error {
        crate::KvistError::Runtime(sav::runtime::Error::Cancelled) => StopReason::Cancelled,
        crate::KvistError::Runtime(sav::runtime::Error::RunBudget { resource, .. }) => {
            StopReason::Limit(*resource)
        }
        crate::KvistError::Runtime(sav::runtime::Error::ContextBudget { .. })
        | crate::KvistError::AgentContextTooSmall { .. } => {
            StopReason::Limit(BudgetResource::Context)
        }
        crate::KvistError::Sav(source)
        | crate::KvistError::AgentModelRequestFailed { source, .. } => match source {
            sav::Error::Cancelled | sav::Error::ModelTransportCancelled => StopReason::Cancelled,
            sav::Error::ModelTransportTimedOut
            | sav::Error::SlotAllocationTimedOut { .. }
            | sav::Error::TtftTimedOut { .. }
            | sav::Error::InterTokenCadenceTimedOut { .. } => {
                StopReason::Limit(BudgetResource::WallTime)
            }
            sav::Error::RepetitiveGeneration { .. } => StopReason::Stalled,
            sav::Error::ModelContextExceeded => StopReason::Limit(BudgetResource::Context),
            _ => StopReason::Failed,
        },
        _ => StopReason::Failed,
    }
}
