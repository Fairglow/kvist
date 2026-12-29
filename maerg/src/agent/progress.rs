use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use sav::loop_detection::{ToolLoopKind, ToolLoopReport};
use sav::runtime::AgentSession;

use super::{LiveRun, RunControls, RunTurn, redact_bounded};
use crate::Result;

const FOCUS_INTERVAL: Duration = Duration::from_secs(15 * 60);
const REFOCUS_INTERVAL: Duration = Duration::from_secs(8 * 60);
const TURNS_PER_INTERVENTION: u8 = 64;
const MAX_RECURRENCES: u8 = 16;
const MAX_STALE_INSPECTIONS: u8 = 8;
// Two context restarts, not three: a third restart rarely recovers a
// read-only loop and mostly burns the remaining wall budget. After two
// restarts with no confirmed change the stall is recorded and the task
// goes to architect refinement instead of continuing to inspect.
const MAX_REFOCUS_RESTARTS: u8 = 2;
const MAX_RECENT_READS: usize = 6;

#[derive(serde::Serialize)]
struct ReadLocator {
    path: String,
    lines: Option<(usize, usize)>,
    #[serde(skip_serializing_if = "Option::is_none")]
    excerpt: Option<String>,
}

pub(super) struct Focus {
    last_intervention: Instant,
    warned: bool,
    recurrences: u8,
    stale_inspections: u8,
    new_inspection: bool,
    turns: u8,
    restarts: u8,
    recent_reads: VecDeque<ReadLocator>,
    last_write_rejection: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Refocus {
    Nudge,
    Elapsed,
    Turns,
    RepeatedTools,
    Exhausted,
}

impl Focus {
    pub(super) fn new(now: Instant) -> Self {
        Self {
            last_intervention: now,
            warned: false,
            recurrences: 0,
            stale_inspections: 0,
            new_inspection: false,
            turns: 0,
            restarts: 0,
            recent_reads: VecDeque::new(),
            last_write_rejection: None,
        }
    }

    pub(super) fn note_file_rejection(&mut self, tool: &str, reason: &str, redactions: &[String]) {
        if matches!(tool, "edit_file" | "write_file") {
            self.last_write_rejection = Some(redact_bounded(
                &format!("{tool}: {reason}"),
                redactions,
                512,
            ));
        }
    }

    pub(super) fn last_write_rejection(&self) -> Option<&str> {
        self.last_write_rejection.as_deref()
    }

    pub(super) fn note_recurrence(&mut self) {
        self.recurrences = self.recurrences.saturating_add(1);
    }

    pub(super) fn note_turn(&mut self) {
        self.turns = self.turns.saturating_add(1);
    }

    pub(super) fn note_inspection(&mut self, new: bool) {
        if new {
            self.new_inspection = true;
            self.stale_inspections = 0;
        } else {
            self.stale_inspections = self.stale_inspections.saturating_add(1);
        }
    }

    pub(super) fn restarts(&self) -> u8 {
        self.restarts
    }

    pub(super) fn note_read(
        &mut self,
        path: &str,
        lines: Option<(usize, usize)>,
        content: &str,
        redactions: &[String],
    ) {
        if path.len() > 256 || redact_bounded(path, redactions, 256) != path {
            return;
        }
        let previous = self
            .recent_reads
            .iter()
            .position(|entry| entry.path == path)
            .and_then(|index| self.recent_reads.remove(index));
        let excerpt = lines
            .filter(|(start, end)| end.saturating_sub(*start) < 40)
            .map(|_| redact_bounded(content, redactions, 512));
        let latest = ReadLocator {
            path: path.into(),
            lines,
            excerpt,
        };
        if self.recent_reads.len() == MAX_RECENT_READS {
            self.recent_reads.pop_front();
        }
        self.recent_reads.push_back(match previous {
            Some(previous) if previous.excerpt.is_some() && latest.excerpt.is_none() => previous,
            _ => latest,
        });
    }

    pub(super) fn reset(&mut self, now: Instant) {
        *self = Self::new(now);
    }

    pub(super) fn at_boundary(&mut self, now: Instant) -> Option<Refocus> {
        let interval = if self.warned {
            REFOCUS_INTERVAL
        } else {
            FOCUS_INTERVAL
        };
        let stale_reads = self.stale_inspections >= MAX_STALE_INSPECTIONS;
        let action = if stale_reads || self.recurrences >= MAX_RECURRENCES {
            Refocus::RepeatedTools
        } else if now.saturating_duration_since(self.last_intervention) >= interval {
            Refocus::Elapsed
        } else if self.turns >= TURNS_PER_INTERVENTION {
            Refocus::Turns
        } else {
            return None;
        };
        self.last_intervention = now;
        self.turns = 0;
        self.recurrences = 0;
        self.stale_inspections = 0;
        let saw_new_inspection = std::mem::take(&mut self.new_inspection);
        if !self.warned && action != Refocus::RepeatedTools {
            self.warned = true;
            return Some(Refocus::Nudge);
        }
        self.warned = true;
        if self.restarts == MAX_REFOCUS_RESTARTS
            || stale_reads && self.restarts >= 1 && !saw_new_inspection
        {
            return Some(Refocus::Exhausted);
        }
        self.restarts += 1;
        Some(action)
    }
}

impl Refocus {
    pub(super) fn apply(
        self,
        focus: &Focus,
        live: &LiveRun,
        session: &mut AgentSession,
        prompt: &str,
        brief: &str,
        redactions: &[String],
    ) -> Result<()> {
        let (kind, reason, notice) = match self {
            Self::Nudge => (
                "task_refocus",
                "no_confirmed_change",
                "No confirmed file change after sustained activity. Kvist is steering toward a focused next step.",
            ),
            Self::Elapsed => (
                "context_rollover",
                "no_confirmed_change",
                "Work is still stalled. Kvist is continuing the same attempt with a fresh model context.",
            ),
            Self::RepeatedTools => (
                "context_rollover",
                "repeated_tool_activity",
                "Repeated tool activity continued after steering. Kvist is continuing the same attempt with a fresh model context.",
            ),
            Self::Turns => (
                "context_rollover",
                "no_confirmed_change_across_turns",
                "Many turns have passed without a confirmed change. Kvist is continuing with a fresh model context.",
            ),
            Self::Exhausted => (
                "task_refocus",
                "refocus_exhausted",
                "Refocus did not produce a confirmed change. Kvist is recording the stall rather than repeating the same investigation.",
            ),
        };
        live.record(
            &serde_json::json!({"type":kind,"data":{
                "reason":reason, "notice":notice, "proposals_replayed":false
            }}),
            true,
        )?;
        if !live.presenting() {
            blad::diagnostic!("{}", redact_bounded(notice, redactions, 4096));
        }
        if self == Self::Exhausted {
            return Ok(());
        }
        if self != Self::Nudge {
            session.restart_context(prompt, None);
            if !brief.is_empty() {
                session.push_user(format!(
                    "Kvist refocus: selected task and requirement excerpts. For more detail, \
                     read the resolved clause.\n{}",
                    redact_bounded(brief, redactions, 4096)
                ));
            }
            if !focus.recent_reads.is_empty() {
                session.push_user(format!(
                    "Kvist refocus: use these previous observations to choose the next action. \
                     Check current file text before making an exact replacement.\n{}",
                    serde_json::json!(focus.recent_reads)
                ));
            }
        }
        if focus.last_write_rejection.is_some() {
            session.push_user(
                "The last file proposal was not applied. For the next change, use a small, \
                 complete tool call at the file named in the brief or located by a focused read.",
            );
        }
        session.push_user(
            "Kvist refocus: Identify the next unmet requirement and the first assertion that would \
             distinguish it from existing behavior. Propose that focused test or the smallest \
             justified edit. If one fact is still missing, inspect the relevant file with a \
             narrow `search` or a `start_line`/`end_line` range. \
             If the fact or artifact is unavailable, call `request_information` alone with what you \
             checked and why it matters. Cite any confirmed change in `report_result`.",
        );
        Ok(())
    }
}

pub(super) fn effect_revision(
    component: &std::path::Path,
    effect: &crate::authoring::CheckedIntent,
    policy: &crate::authoring::BrokerPolicy,
) -> Result<Option<String>> {
    let path = crate::authoring::normalize_destination(component, &effect.destination, policy)
        .map_err(|reason| crate::KvistError::AuthoringEffectFailed {
            call_id: effect.call_id.clone(),
            reason,
        })?;
    crate::authoring::apply::verify_no_follow_ancestors(
        component,
        path.parent().map(std::path::Path::to_path_buf),
    )?;
    match crate::file_io::read_text_bounded(&path, crate::authoring::MAX_CONTENT_BYTES) {
        Ok(contents) => Ok(Some(hex::encode(<sha2::Sha256 as sha2::Digest>::digest(
            contents.as_bytes(),
        )))),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(crate::KvistError::Io {
            operation: "inspect authoring effect revision",
            path,
            source,
        }),
    }
}

pub(super) fn interrupt_batch(
    turn: &RunTurn,
    steering: &RunControls<'_>,
    session: &mut AgentSession,
) -> Result<()> {
    skip_remaining_batch(
        turn,
        steering,
        session,
        "not executed: remaining batch interrupted before dispatch; reconcile completed results before proposing a different safe strategy",
    )
}

pub(super) fn reject_malformed_read_batch(
    turn: &mut RunTurn,
    reads: &[crate::authoring::ReadRecord],
    steering: &RunControls<'_>,
    session: &mut AgentSession,
) -> Result<()> {
    use sav::runtime::{EffectCertainty, ToolFailureCategory};

    let mut revisions = reads
        .iter()
        .filter(|read| read.outcome == crate::authoring::ReadOutcome::ArgumentRevision)
        .peekable();
    for intent in &turn.turn.tool_intents {
        let reason = if let Some(read) = revisions.next_if(|read| read.call_id == intent.id) {
            super::failure::record(
                steering.live,
                &read.tool,
                &read.call_id,
                ToolFailureCategory::InvalidRequest,
                EffectCertainty::NotExecuted,
                &read.content,
                steering.redactions,
            )?;
            turn.reads.push(read.clone());
            &read.content
        } else {
            "not executed: another call in this batch needs corrected read arguments; resubmit only necessary calls"
        };
        steering.skip_calls_with_reason(std::iter::once(intent), session, reason)?;
    }
    Ok(())
}

pub(super) fn skip_remaining_batch(
    turn: &RunTurn,
    steering: &RunControls<'_>,
    session: &mut AgentSession,
    reason: &str,
) -> Result<()> {
    steering.skip_calls_with_reason(
        turn.turn.tool_intents.iter().filter(|intent| {
            !turn.reads.iter().any(|read| read.call_id == intent.id)
                && !turn
                    .effects
                    .iter()
                    .any(|effect| effect.call_id == intent.id)
                && !turn
                    .accepted_requests
                    .iter()
                    .any(|request| request.call_id == intent.id)
        }),
        session,
        reason,
    )
}

pub(super) fn steer(
    report: &ToolLoopReport,
    interventions: &mut u64,
    live: &LiveRun,
    session: &mut AgentSession,
    redactions: &[String],
) -> Result<()> {
    let attempt = interventions.saturating_add(1);
    let (cause, next_step) = match report.kind {
        ToolLoopKind::RepeatedObservation => (
            "The same tool call returned unchanged information",
            "Use the result already in context. If a specific fact is still missing, use `read_file` with a focused `search` or a new `start_line`/`end_line` range, or inspect a different relevant path.",
        ),
        ToolLoopKind::RepeatedFailure => (
            "Tool calls returned the same error",
            "Read the error in the tool result and correct its cause before trying again, or choose another supported tool or path.",
        ),
        ToolLoopKind::RepeatedAction => (
            "An effect was proposed again without an observed change",
            "Check the prior result and current state. If a change is still needed, propose a small targeted edit based on what is actually present.",
        ),
        ToolLoopKind::ActionCycle => (
            "A sequence of tool calls and results repeated",
            "Use the results already obtained to make the next targeted change or check one specific missing fact with a different call.",
        ),
    };
    let refocus = if attempt > 2 {
        " Revisit the next unmet requirement and prefer a concrete step over more exploration."
    } else {
        ""
    };
    let feedback = format!(
        "Kvist recovery: {cause}. {next_step}{refocus} \
         Use the current file state as your baseline. If the change is ready, call `report_result` \
         with a confirmed changed file. If a necessary fact or artifact is unavailable after \
         focused inspection, use `request_information` alone."
    );
    let notice = attempt.is_power_of_two().then(|| {
        format!(
            "{cause} (tool steering #{attempt}). Kvist is guiding the model to a different step and continuing the task."
        )
    });
    live.record(
        &serde_json::json!({"type":"tool_recovery","data":{
            "kind":report.kind,"period":report.period,"copies":report.copies,
            "attempt":attempt,"feedback":feedback,"notice":notice
        }}),
        true,
    )?;
    if let Some(notice) = notice
        && !live.presenting()
    {
        blad::diagnostic!("{}", redact_bounded(&notice, redactions, 4096));
    }
    session.push_user(feedback);
    *interventions = attempt;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::authoring::{CheckedIntent, EffectOp};
    use std::fs;

    #[test]
    fn focus_nudges_then_refreshes_on_elapsed_stagnation_and_resets_after_progress() {
        let start = Instant::now();
        let interval = Duration::from_secs(900);
        let mut focus = Focus::new(start);
        assert_eq!(
            focus.at_boundary(start + interval - Duration::from_millis(1)),
            None
        );
        assert_eq!(focus.at_boundary(start + interval), Some(Refocus::Nudge));
        assert_eq!(focus.at_boundary(start + interval), None);
        assert_eq!(
            focus.at_boundary(start + interval + REFOCUS_INTERVAL),
            Some(Refocus::Elapsed)
        );
        let progress = start + interval * 3;
        for _ in 0..7 {
            focus.note_recurrence();
        }
        focus.reset(progress);
        focus.note_recurrence();
        assert_eq!(focus.at_boundary(progress), None);
        assert_eq!(focus.at_boundary(progress + interval), Some(Refocus::Nudge));
    }

    #[test]
    fn repeated_inspection_cannot_keep_restarting_a_task() {
        let now = Instant::now();
        let mut focus = Focus::new(now);
        for expected in
            std::iter::repeat_n(Refocus::RepeatedTools, usize::from(MAX_REFOCUS_RESTARTS))
                .chain(std::iter::once(Refocus::Exhausted))
        {
            for _ in 0..MAX_RECURRENCES {
                focus.note_recurrence();
            }
            assert_eq!(focus.at_boundary(now), Some(expected));
        }
        focus.reset(now);
        for _ in 0..MAX_RECURRENCES {
            focus.note_recurrence();
        }
        assert_eq!(focus.at_boundary(now), Some(Refocus::RepeatedTools));
    }

    #[test]
    fn identical_successful_reads_stop_early_if_refocus_finds_nothing_new() {
        let now = Instant::now();
        let mut focus = Focus::new(now);
        let repeat_reads = |focus: &mut Focus| {
            for _ in 0..MAX_STALE_INSPECTIONS {
                focus.note_inspection(false);
            }
            focus.at_boundary(now)
        };
        focus.note_inspection(true);
        assert_eq!(repeat_reads(&mut focus), Some(Refocus::RepeatedTools));
        focus.note_inspection(true);
        assert_eq!(repeat_reads(&mut focus), Some(Refocus::RepeatedTools));
        assert_eq!(repeat_reads(&mut focus), Some(Refocus::Exhausted));
        assert_eq!(focus.restarts(), 2);
    }

    #[test]
    fn many_distinct_turns_without_an_edit_trigger_guidance_without_waiting_for_the_timer() {
        let now = Instant::now();
        let mut focus = Focus::new(now);
        for _ in 1..TURNS_PER_INTERVENTION {
            focus.note_turn();
        }
        assert_eq!(focus.at_boundary(now), None);
        focus.note_turn();
        assert_eq!(focus.at_boundary(now), Some(Refocus::Nudge));
        for _ in 0..TURNS_PER_INTERVENTION {
            focus.note_turn();
        }
        assert_eq!(focus.at_boundary(now), Some(Refocus::Turns));
        focus.reset(now);
        assert_eq!(focus.at_boundary(now), None);
    }

    #[test]
    fn focus_retains_a_redacted_narrow_read_over_a_broad_read() {
        let mut focus = Focus::new(Instant::now());
        let secret = "sensitive_value".to_owned();
        let redactions = std::slice::from_ref(&secret);
        focus.note_read(
            "src/file.rs",
            Some((12, 14)),
            &format!("focused: {secret} {}", "x".repeat(512)),
            redactions,
        );
        focus.note_read("src/file.rs", Some((1, 200)), "broad", redactions);
        focus.note_read(&secret, Some((1, 1)), "private path", redactions);

        assert_eq!(focus.recent_reads.len(), 1);
        assert_eq!(focus.recent_reads[0].lines, Some((12, 14)));
        let excerpt = focus.recent_reads[0].excerpt.as_deref().unwrap();
        assert!(excerpt.starts_with("focused: "));
        assert!(!excerpt.contains(&secret));
        assert_eq!(excerpt.len(), 512);
    }

    fn effect() -> CheckedIntent {
        CheckedIntent {
            call_id: "fixture".into(),
            tool: "write_file".into(),
            op: EffectOp::Create,
            destination: "src/file.rs".into(),
            content_identity: String::new(),
            edit: None,
            content_bytes: 0,
            purpose: "fixture".into(),
            execution_tier: crate::agn::ExecutionTier::Sandboxed,
        }
    }

    #[test]
    fn phase3_revision_tracks_actual_bytes_not_success_claims() {
        let dir = tempfile::tempdir_in(".").expect("workspace");
        fs::create_dir(dir.path().join("src")).expect("source");
        let effect = effect();
        let policy = crate::authoring::BrokerPolicy::default();
        assert_eq!(
            effect_revision(dir.path(), &effect, &policy).expect("absent"),
            None
        );
        fs::write(dir.path().join("src/file.rs"), "// initial\n").expect("file");
        let before = effect_revision(dir.path(), &effect, &policy).expect("before");
        assert_eq!(
            before,
            effect_revision(dir.path(), &effect, &policy).expect("unchanged")
        );
        fs::write(dir.path().join("src/file.rs"), "// changed\n").expect("change");
        assert_ne!(
            before,
            effect_revision(dir.path(), &effect, &policy).expect("after")
        );
    }

    #[test]
    fn phase3_revision_refuses_linked_ancestors() {
        let dir = tempfile::tempdir_in(".").expect("workspace");
        let outside = tempfile::tempdir_in(".").expect("outside fixture");
        fs::write(outside.path().join("file.rs"), "// outside grant\n").expect("file");
        std::os::unix::fs::symlink(
            outside.path().canonicalize().expect("canonical"),
            dir.path().join("src"),
        )
        .expect("link");
        assert!(effect_revision(dir.path(), &effect(), &Default::default()).is_err());
    }

    #[test]
    fn phase3_revision_read_failure_is_not_progress() {
        let dir = tempfile::tempdir_in(".").expect("workspace");
        fs::create_dir(dir.path().join("src")).expect("source");
        fs::write(
            dir.path().join("src/file.rs"),
            vec![b'x'; crate::authoring::MAX_CONTENT_BYTES + 1],
        )
        .expect("oversize");
        assert!(effect_revision(dir.path(), &effect(), &Default::default()).is_err());
    }

    #[test]
    fn malformed_read_batch_records_revision_and_withholds_siblings() {
        use crate::authoring::{ReadOutcome, ReadRecord};
        use sav::runtime::AgentSession;

        let fixture = tempfile::tempdir_in(".").expect("workspace");
        let path = fixture.path().join("malformed-batch.events.jsonl");
        let live = LiveRun::create(&path, "malformed-batch", "task", "fixture", &[]).expect("live");
        let mailbox = sav::runtime::ControlMailbox::default();
        mailbox.begin_run().expect("begin");
        let cancellation = sav::CancellationToken::new();
        let steering = super::super::RunControls {
            mailbox: &mailbox,
            cancellation: &cancellation,
            live: &live,
            redactions: &[],
        };
        let turn = sav::ModelTurn {
            text: "read two files".into(),
            reasoning: None,
            tool_intents: vec![
                sav::ToolIntent {
                    id: "call-a".into(),
                    provider_id: None,
                    name: "read_file".into(),
                    arguments: serde_json::json!({"path":"src/a.rs"}),
                },
                sav::ToolIntent {
                    id: "call-b".into(),
                    provider_id: None,
                    name: "read_file".into(),
                    arguments: serde_json::json!({"path":"src/b.rs"}),
                },
            ],
            finish_reason: sav::FinishReason::ToolCalls,
            provider: sav::LocalModelProvider::Ollama,
            model: "fixture".into(),
            response_id: None,
            provider_request_id: None,
            timings: None,
            usage: None,
        };
        let reads = vec![ReadRecord {
            call_id: "call-a".into(),
            tool: "read_file".into(),
            path: "invalid-read-arguments".into(),
            content: "not executed: missing required argument `path`".into(),
            outcome: ReadOutcome::ArgumentRevision,
        }];
        let mut session = AgentSession::new(
            sav::runtime::ModelIdentity {
                id: "fixture".into(),
                model: "fixture".into(),
            },
            sav::ReasoningEffort::None,
            vec![],
            "system".into(),
        );
        session.begin_task("task");
        session.apply_assistant(turn.clone());
        let mut current = super::super::RunTurn {
            turn,
            reads: Vec::new(),
            effects: Vec::new(),
            drops: Vec::new(),
            surfaced_decisions: Vec::new(),
            accepted_requests: Vec::new(),
            result_report: None,
        };
        reject_malformed_read_batch(&mut current, &reads, &steering, &mut session).expect("reject");
        assert_eq!(current.reads.len(), 1);
        assert_eq!(current.reads[0].call_id, "call-a");
        let events = fs::read_to_string(&path).expect("journal");
        let lines: Vec<&str> = events.lines().collect();
        let failures: Vec<_> = lines
            .iter()
            .filter(|line| line.contains("\"type\":\"tool_failure\""))
            .collect();
        assert_eq!(
            failures.len(),
            1,
            "only the malformed read records a failure"
        );
        assert!(failures[0].contains("call-a"));
        assert!(!failures[0].contains("call-b"));
        let withheld: Vec<_> = lines
            .iter()
            .filter(|line| line.contains("\"not_executed\":true"))
            .collect();
        assert_eq!(withheld.len(), 2, "both calls receive a tool result");
        assert!(withheld[0].contains("call-a"));
        assert!(withheld[0].contains("missing required argument"));
        assert!(withheld[1].contains("call-b"));
        assert!(withheld[1].contains("another call in this batch needs corrected read arguments"));
        live.finish("rejected").expect("finish");
    }
}
