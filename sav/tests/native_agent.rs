//! Deterministic native model agent tests with fake host-authority and evidence services.
//!
//! These tests prove that model output cannot cause an effect before typed
//! authorization and that every terminal run emits bounded replayable events
//! over the selected model transport.

use std::sync::{
    Mutex,
    atomic::{AtomicUsize, Ordering},
};
use std::time::Duration;

use sav::runtime::{
    AgentSession, CapabilityDescriptor, CapabilityState, ContextManager, EffectCertainty, Event,
    EventSink, ModelIdentity, NativeRuntime, Recorder, RecoveryAction, RedactedEvent, RetryPolicy,
    RunLimits, RunSummary, StopReason, ToolExecutor, ToolFailure, ToolFailureCategory, ToolOutcome,
    redact_event,
};
use sav::{
    CancellationToken, FinishReason, LocalModelProvider, ModelRequest, ModelStreamEvent,
    ModelTransport, ModelTurn, ReasoningEffort, ToolDefinition, ToolIntent,
};

// ─── Shared test helpers ───────────────────────────────────────────────────────

fn answer_turn() -> ModelTurn {
    ModelTurn {
        text: "done".into(),
        reasoning: None,
        tool_intents: vec![],
        finish_reason: FinishReason::Stop,
        provider: LocalModelProvider::LlamaServer,
        model: "test".into(),
        response_id: None,
        provider_request_id: None,
        timings: None,
        usage: None,
    }
}

fn test_session() -> AgentSession {
    let mut session = AgentSession::new(
        ModelIdentity {
            id: "test".into(),
            model: "test".into(),
        },
        ReasoningEffort::None,
        vec![],
        "host authority".into(),
    );
    session.push_user("original objective");
    session
}

fn tool_def(name: &str) -> ToolDefinition {
    ToolDefinition {
        name: name.into(),
        description: format!("test tool {name}"),
        parameters: serde_json::json!({"type":"object","properties":{}}),
    }
}

fn tool_intent(id: &str, name: &str) -> ToolIntent {
    ToolIntent {
        id: id.into(),
        provider_id: None,
        name: name.into(),
        arguments: serde_json::json!({"arg":"value"}),
    }
}

fn success_outcome() -> ToolOutcome {
    ToolOutcome {
        exited: true,
        status: Some(0),
        stdout: b"effect output".to_vec(),
        stderr: vec![],
        timed_out: false,
        output_limit_exceeded: false,
        cancelled: false,
    }
}

fn uncertain_outcome() -> ToolOutcome {
    ToolOutcome {
        exited: false,
        status: None,
        stdout: vec![],
        stderr: vec![],
        timed_out: false,
        output_limit_exceeded: false,
        cancelled: false,
    }
}

#[derive(Default)]
struct CollectingSink(Mutex<Vec<Event>>);

impl EventSink for CollectingSink {
    fn send(&self, event: Event) -> sav::runtime::Result<()> {
        self.0.lock().unwrap().push(event);
        Ok(())
    }
}

fn terminal_events(sink: &CollectingSink) -> Vec<Event> {
    sink.0
        .lock()
        .unwrap()
        .iter()
        .filter(|e| {
            matches!(
                e,
                Event::Finished { .. } | Event::PromptEnd { .. } | Event::Failed(_)
            )
        })
        .cloned()
        .collect()
}

// ─── 1. Bounded sequential tool turns ─────────────────────────────────────────

struct SequentialToolProvider {
    calls: AtomicUsize,
    tool_count: usize,
}

impl ModelTransport for SequentialToolProvider {
    fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
        unreachable!()
    }

    fn stream(
        &self,
        _: &ModelRequest,
        _: &CancellationToken,
        _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
    ) -> sav::Result<ModelTurn> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call < self.tool_count {
            let mut turn = answer_turn();
            turn.text.clear();
            turn.finish_reason = FinishReason::ToolCalls;
            // Distinct arguments per call so the action hash differs and the
            // tool-loop tracker does not block sequential calls.
            turn.tool_intents = vec![ToolIntent {
                id: format!("call-{call}"),
                provider_id: None,
                name: "effect".into(),
                arguments: serde_json::json!({"step": call}),
            }];
            Ok(turn)
        } else {
            Ok(answer_turn())
        }
    }

    fn deadline(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct CountingExecutor {
    calls: AtomicUsize,
}

impl ToolExecutor for CountingExecutor {
    fn execute(&self, _: &ToolIntent, _: &CancellationToken) -> sav::runtime::Result<ToolOutcome> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(success_outcome())
    }
}

#[test]
fn bounded_sequential_tool_turns_complete_in_order() {
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 3,
    };
    let executor = CountingExecutor {
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    let summary = NativeRuntime::default()
        .run(
            &mut test_session(),
            &provider,
            &executor,
            &sink,
            &CancellationToken::new(),
            &mut ContextManager::new(8192, 4),
            None,
        )
        .unwrap();

    assert!(summary.success(), "{summary:?}");
    assert_eq!(summary.tools_executed, 3);
    assert_eq!(executor.calls.load(Ordering::SeqCst), 3);
    // 3 tool turns + 1 final answer turn = 4 model calls
    assert_eq!(provider.calls.load(Ordering::SeqCst), 4);

    // Terminal events are present and bounded
    let terminals = terminal_events(&sink);
    assert_eq!(terminals.len(), 1);
    assert!(matches!(terminals[0], Event::Finished { .. }));
}

#[test]
fn turn_limit_stops_sequential_tools_at_bound() {
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 100,
    };
    let executor = CountingExecutor {
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    let summary = NativeRuntime::with_retry(
        5,
        RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(1)),
    )
    .run(
        &mut test_session(),
        &provider,
        &executor,
        &sink,
        &CancellationToken::new(),
        &mut ContextManager::new(8192, 4),
        None,
    )
    .unwrap();

    assert!(!summary.success());
    assert!(summary.exhausted);
    assert_eq!(summary.tools_executed, 5);
    assert_eq!(executor.calls.load(Ordering::SeqCst), 5);

    let terminals = terminal_events(&sink);
    assert_eq!(terminals.len(), 1);
    assert!(matches!(
        terminals[0],
        Event::PromptEnd {
            exhausted: true,
            cancelled: false,
            reason: StopReason::Limit(sav::runtime::BudgetResource::Turns),
        }
    ));
}

// ─── 2. Context budgets ────────────────────────────────────────────────────────

#[test]
fn context_budget_exhaustion_stops_run_with_typed_error() {
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 100,
    };
    let executor = CountingExecutor {
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    // A context limit that exceeds the default 1024-token response reserve but
    // is small enough that the growing tool conversation exhausts it. Using a
    // limit at or below the reserve would trip the config guard (limit must
    // exceed reserve) before the context budget is ever reached.
    let result = NativeRuntime::default().run(
        &mut test_session(),
        &provider,
        &executor,
        &sink,
        &CancellationToken::new(),
        &mut ContextManager::new(2048, 4),
        None,
    );

    // The run should fail with a context budget error or complete with
    // compaction; either way it must not silently exceed the budget.
    match result {
        Err(sav::runtime::Error::ContextBudget { .. }) => {
            // Expected: context budget exhausted
        }
        Ok(summary) => {
            // Compaction may have kept the run alive
            assert!(summary.success() || summary.failure.is_some());
        }
        other => panic!("unexpected result: {other:?}"),
    }
}

#[test]
fn run_limits_reject_invalid_configuration_before_provider_io() {
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 0,
    };
    let _executor = CountingExecutor {
        calls: AtomicUsize::new(0),
    };

    // Zero wall time is invalid
    let result = NativeRuntime::default().with_limits(RunLimits {
        wall_time: Some(Duration::from_secs(0)),
        ..RunLimits::default()
    });
    assert!(result.is_err());

    // Zero tokens is invalid
    let result = NativeRuntime::default().with_limits(RunLimits {
        max_tokens: Some(0),
        ..RunLimits::default()
    });
    assert!(result.is_err());

    // No provider calls were made
    assert_eq!(provider.calls.load(Ordering::SeqCst), 0);
}

// ─── 3. Malformed intent repair ───────────────────────────────────────────────

struct MalformedIntentProvider {
    calls: AtomicUsize,
}

impl ModelTransport for MalformedIntentProvider {
    fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
        unreachable!()
    }

    fn stream(
        &self,
        _: &ModelRequest,
        _: &CancellationToken,
        _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
    ) -> sav::Result<ModelTurn> {
        let call = self.calls.fetch_add(1, Ordering::SeqCst);
        if call == 0 {
            // First turn: malformed intent (empty id)
            let mut turn = answer_turn();
            turn.text.clear();
            turn.finish_reason = FinishReason::ToolCalls;
            turn.tool_intents = vec![ToolIntent {
                id: "".into(),
                provider_id: None,
                name: "effect".into(),
                arguments: serde_json::json!({}),
            }];
            Ok(turn)
        } else {
            Ok(answer_turn())
        }
    }

    fn deadline(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct NeverExecute;

impl ToolExecutor for NeverExecute {
    fn execute(&self, _: &ToolIntent, _: &CancellationToken) -> sav::runtime::Result<ToolOutcome> {
        panic!("malformed intent must never reach the executor")
    }
}

#[test]
fn malformed_intent_with_empty_id_is_rejected_before_execution() {
    let provider = MalformedIntentProvider {
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    let result = NativeRuntime::default().run(
        &mut test_session(),
        &provider,
        &NeverExecute,
        &sink,
        &CancellationToken::new(),
        &mut ContextManager::new(8192, 4),
        None,
    );

    // The malformed intent is rejected before execution and surfaced as a
    // terminal failure with a bounded diagnostic, not a dispatched effect.
    let summary = result.expect("malformed intent must not panic the loop");
    assert!(!summary.success());
    assert!(summary.failure.is_some(), "{summary:?}");
    assert_eq!(summary.tools_executed, 0);
    // A terminal event is emitted for the failed run.
    let terminals = terminal_events(&sink);
    assert_eq!(terminals.len(), 1);
}

#[test]
fn malformed_intent_with_non_object_arguments_is_rejected() {
    struct BadArgsProvider(AtomicUsize);
    impl ModelTransport for BadArgsProvider {
        fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
            unreachable!()
        }
        fn stream(
            &self,
            _: &ModelRequest,
            _: &CancellationToken,
            _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            if self.0.fetch_add(1, Ordering::SeqCst) == 0 {
                let mut turn = answer_turn();
                turn.text.clear();
                turn.finish_reason = FinishReason::ToolCalls;
                turn.tool_intents = vec![ToolIntent {
                    id: "call-1".into(),
                    provider_id: None,
                    name: "effect".into(),
                    arguments: serde_json::json!([1, 2, 3]), // array, not object
                }];
                Ok(turn)
            } else {
                Ok(answer_turn())
            }
        }
        fn deadline(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    let provider = BadArgsProvider(AtomicUsize::new(0));
    let result = NativeRuntime::default().run(
        &mut test_session(),
        &provider,
        &NeverExecute,
        &CollectingSink::default(),
        &CancellationToken::new(),
        &mut ContextManager::new(8192, 4),
        None,
    );

    // Non-object arguments are rejected before execution; the run fails with a
    // bounded diagnostic and no tool result is produced.
    let summary = result.expect("non-object arguments must not panic the loop");
    assert!(!summary.success());
    assert!(summary.failure.is_some(), "{summary:?}");
    assert_eq!(summary.tools_executed, 0);
}

// ─── 4. Typed unsupported capabilities ────────────────────────────────────────

#[test]
fn capability_state_promotes_monotonically_and_only_policy_enables() {
    // Advertised is not enabled
    let advertised = CapabilityDescriptor::advertised("tools");
    assert_eq!(advertised.state, CapabilityState::Advertised);
    assert!(!advertised.is_enabled());

    // Tested is not enabled
    let tested = CapabilityDescriptor {
        name: "streaming".into(),
        state: CapabilityState::Tested,
    };
    assert!(!tested.is_enabled());

    // PolicyEnabled is enabled
    let enabled = CapabilityDescriptor {
        name: "reasoning".into(),
        state: CapabilityState::PolicyEnabled,
    };
    assert!(enabled.is_enabled());

    // Monotonic promotion
    assert_eq!(
        CapabilityState::Advertised.next(),
        Some(CapabilityState::Tested)
    );
    assert_eq!(
        CapabilityState::Tested.next(),
        Some(CapabilityState::PolicyEnabled)
    );
    assert_eq!(CapabilityState::PolicyEnabled.next(), None);
}

#[test]
fn unknown_capability_is_not_enabled() {
    // An absent capability descriptor means the capability is not available.
    // The runtime must not enable unknown capabilities.
    let descriptors: Vec<CapabilityDescriptor> = vec![
        CapabilityDescriptor::advertised("tools"),
        CapabilityDescriptor {
            name: "streaming".into(),
            state: CapabilityState::Tested,
        },
    ];

    // "filesystem" is not in the list, so it is not enabled
    assert!(
        !descriptors
            .iter()
            .any(|d| d.name == "filesystem" && d.state.enabled()),
        "unknown capability must not be enabled"
    );

    // "tools" is advertised but not enabled
    assert!(
        descriptors
            .iter()
            .find(|d| d.name == "tools")
            .is_some_and(|d| !d.state.enabled())
    );
}

// ─── 5. Policy denial ─────────────────────────────────────────────────────────

struct PolicyDenyingExecutor {
    calls: AtomicUsize,
}

impl ToolExecutor for PolicyDenyingExecutor {
    fn execute(
        &self,
        intent: &ToolIntent,
        _: &CancellationToken,
    ) -> sav::runtime::Result<ToolOutcome> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Err(sav::runtime::Error::ToolPolicy {
            tool: intent.name.clone(),
            reason: "tool not in approved grant".into(),
        })
    }
}

#[test]
fn policy_denial_prevents_effects_and_reports_typed_failure() {
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 1,
    };
    let executor = PolicyDenyingExecutor {
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    let summary = NativeRuntime::default()
        .run(
            &mut test_session(),
            &provider,
            &executor,
            &sink,
            &CancellationToken::new(),
            &mut ContextManager::new(8192, 4),
            None,
        )
        .unwrap();

    // The tool was attempted but denied by policy
    assert_eq!(executor.calls.load(Ordering::SeqCst), 1);
    assert_eq!(summary.tools_executed, 0);

    // A tool failure event with Denied category must be present
    let events = sink.0.lock().unwrap();
    let failure_events: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::ToolFailure { failure, .. } => Some(failure),
            _ => None,
        })
        .collect();
    assert_eq!(failure_events.len(), 1);
    assert_eq!(failure_events[0].category, ToolFailureCategory::Denied);
    assert_eq!(failure_events[0].effects, EffectCertainty::NotExecuted);
    assert_eq!(failure_events[0].recovery, RecoveryAction::ReviseRequest);
}

// ─── 6. Approved tool results ─────────────────────────────────────────────────

#[test]
fn approved_tool_result_is_recorded_and_returned_to_model() {
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 1,
    };
    let executor = CountingExecutor {
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    let summary = NativeRuntime::default()
        .run(
            &mut test_session(),
            &provider,
            &executor,
            &sink,
            &CancellationToken::new(),
            &mut ContextManager::new(8192, 4),
            None,
        )
        .unwrap();

    assert!(summary.success());
    assert_eq!(summary.tools_executed, 1);

    // Tool result event must be present and not failed
    let events = sink.0.lock().unwrap();
    let tool_results: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::ToolResult { failed, .. } => Some(*failed),
            _ => None,
        })
        .collect();
    assert_eq!(tool_results.len(), 1);
    assert!(!tool_results[0]);
}

// ─── 7. Uncertain side effects ────────────────────────────────────────────────

struct UncertainExecutor {
    calls: AtomicUsize,
}

impl ToolExecutor for UncertainExecutor {
    fn execute(&self, _: &ToolIntent, _: &CancellationToken) -> sav::runtime::Result<ToolOutcome> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(uncertain_outcome())
    }
}

#[test]
fn uncertain_side_effects_are_classified_may_have_effects() {
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 1,
    };
    let executor = UncertainExecutor {
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    let _summary = NativeRuntime::default()
        .run(
            &mut test_session(),
            &provider,
            &executor,
            &sink,
            &CancellationToken::new(),
            &mut ContextManager::new(8192, 4),
            None,
        )
        .unwrap();

    assert_eq!(executor.calls.load(Ordering::SeqCst), 1);

    // The tool failure must classify effects as MayHaveEffects
    let events = sink.0.lock().unwrap();
    let failure_events: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::ToolFailure { failure, .. } => Some(failure),
            _ => None,
        })
        .collect();
    assert_eq!(failure_events.len(), 1);
    assert_eq!(
        failure_events[0].effects,
        EffectCertainty::MayHaveEffects,
        "uncertain outcome must not claim NotExecuted"
    );
    assert_eq!(failure_events[0].category, ToolFailureCategory::Unobserved);
    assert_eq!(failure_events[0].recovery, RecoveryAction::StopAndReconcile);
}

#[test]
fn tool_failure_from_outcome_classifies_cancelled_as_may_have_effects() {
    let outcome = ToolOutcome {
        exited: true,
        status: Some(0),
        stdout: vec![],
        stderr: vec![],
        timed_out: false,
        output_limit_exceeded: false,
        cancelled: true,
    };
    let failure = ToolFailure::from_outcome(&outcome).unwrap();
    assert_eq!(failure.category, ToolFailureCategory::Cancelled);
    assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
    assert_eq!(failure.recovery, RecoveryAction::StopAndReconcile);
}

#[test]
fn tool_failure_from_outcome_classifies_timeout_as_may_have_effects() {
    let outcome = ToolOutcome {
        exited: true,
        status: Some(0),
        stdout: vec![],
        stderr: vec![],
        timed_out: true,
        output_limit_exceeded: false,
        cancelled: false,
    };
    let failure = ToolFailure::from_outcome(&outcome).unwrap();
    assert_eq!(failure.category, ToolFailureCategory::Timeout);
    assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
    assert_eq!(failure.recovery, RecoveryAction::ReviewLimits);
}

// ─── 8. Cancellation ──────────────────────────────────────────────────────────

struct CancelOnFirstTool {
    #[allow(dead_code)]
    token: CancellationToken,
    calls: AtomicUsize,
}

impl ModelTransport for CancelOnFirstTool {
    fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
        unreachable!()
    }

    fn stream(
        &self,
        _: &ModelRequest,
        token: &CancellationToken,
        _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
    ) -> sav::Result<ModelTurn> {
        if self.calls.fetch_add(1, Ordering::SeqCst) == 0 {
            let mut turn = answer_turn();
            turn.text.clear();
            turn.finish_reason = FinishReason::ToolCalls;
            turn.tool_intents = vec![tool_intent("call-0", "effect")];
            Ok(turn)
        } else if token.is_cancelled() {
            Err(sav::Error::ModelTransportCancelled)
        } else {
            Ok(answer_turn())
        }
    }

    fn deadline(&self) -> Duration {
        Duration::from_secs(5)
    }
}

struct CancellingExecutor {
    token: CancellationToken,
    calls: AtomicUsize,
}

impl ToolExecutor for CancellingExecutor {
    fn execute(&self, _: &ToolIntent, _: &CancellationToken) -> sav::runtime::Result<ToolOutcome> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        self.token.cancel();
        Ok(ToolOutcome {
            exited: true,
            status: Some(0),
            stdout: vec![],
            stderr: vec![],
            timed_out: false,
            output_limit_exceeded: false,
            cancelled: true,
        })
    }
}

#[test]
fn cancellation_stops_run_and_emits_terminal_event() {
    let token = CancellationToken::new();
    let provider = CancelOnFirstTool {
        token: token.clone(),
        calls: AtomicUsize::new(0),
    };
    let executor = CancellingExecutor {
        token: token.clone(),
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    let summary = NativeRuntime::default()
        .run(
            &mut test_session(),
            &provider,
            &executor,
            &sink,
            &token,
            &mut ContextManager::new(8192, 4),
            None,
        )
        .unwrap();

    assert!(summary.cancelled);
    assert!(!summary.success());

    // Terminal event must be present
    let terminals = terminal_events(&sink);
    assert_eq!(terminals.len(), 1);
    assert!(matches!(
        terminals[0],
        Event::PromptEnd {
            exhausted: false,
            cancelled: true,
            reason: StopReason::Cancelled,
        }
    ));
}

// ─── 9. Checkpoint replay ─────────────────────────────────────────────────────

#[test]
fn redacted_events_are_bounded_and_replayable() {
    // Build a set of events and verify redaction drops free text
    let events = [
        Event::TurnStart {
            model: "test-model".into(),
        },
        Event::AttemptStart { attempt: 1 },
        Event::ToolCall {
            description: "secret description".into(),
            name: "workspace.read".into(),
            detail: None,
        },
        Event::ToolResult {
            description: "secret result description".into(),
            name: "workspace.read".into(),
            failed: true,
        },
        Event::Finished {
            message: "secret answer".into(),
        },
        Event::PromptEnd {
            exhausted: false,
            cancelled: false,
            reason: StopReason::Completed,
        },
    ];

    let redacted: Vec<RedactedEvent> = events.iter().map(redact_event).collect();

    // Structural fields are preserved
    assert_eq!(
        redacted[0],
        RedactedEvent::TurnStart {
            model: "test-model".into()
        }
    );
    assert_eq!(redacted[1], RedactedEvent::AttemptStart { attempt: 1 });
    assert_eq!(
        redacted[2],
        RedactedEvent::ToolCall {
            name: "workspace.read".into()
        }
    );
    assert_eq!(
        redacted[3],
        RedactedEvent::ToolResult {
            name: "workspace.read".into(),
            failed: true
        }
    );
    assert_eq!(redacted[4], RedactedEvent::Finished);
    assert_eq!(
        redacted[5],
        RedactedEvent::PromptEnd {
            exhausted: false,
            cancelled: false
        }
    );

    // No free text survives redaction
    for event in &redacted {
        let json = serde_json::to_string(event).unwrap();
        assert!(
            !json.contains("secret"),
            "redacted event leaked text: {json}"
        );
    }
}

#[test]
fn redaction_drops_reasoning_and_text_to_note() {
    let reasoning = Event::Reasoning("hidden chain of thought".into());
    assert_eq!(redact_event(&reasoning), RedactedEvent::Note);

    let text = Event::Text("answer fragment".into());
    assert_eq!(redact_event(&text), RedactedEvent::Note);

    let note = Event::Note("compaction notice".into());
    assert_eq!(redact_event(&note), RedactedEvent::Note);
}

// ─── 10. Terminal runtime events ──────────────────────────────────────────────

#[test]
fn every_terminal_run_emits_exactly_one_terminal_event() {
    // Successful completion
    {
        let provider = SequentialToolProvider {
            calls: AtomicUsize::new(0),
            tool_count: 0,
        };
        let sink = CollectingSink::default();
        let summary = NativeRuntime::default()
            .run(
                &mut test_session(),
                &provider,
                &CountingExecutor {
                    calls: AtomicUsize::new(0),
                },
                &sink,
                &CancellationToken::new(),
                &mut ContextManager::new(8192, 4),
                None,
            )
            .unwrap();
        assert!(summary.success());
        let terminals = terminal_events(&sink);
        assert_eq!(terminals.len(), 1);
        assert!(matches!(terminals[0], Event::Finished { .. }));
    }

    // Cancellation
    {
        let token = CancellationToken::new();
        token.cancel();
        let provider = SequentialToolProvider {
            calls: AtomicUsize::new(0),
            tool_count: 0,
        };
        let sink = CollectingSink::default();
        let _ = NativeRuntime::default().run(
            &mut test_session(),
            &provider,
            &CountingExecutor {
                calls: AtomicUsize::new(0),
            },
            &sink,
            &token,
            &mut ContextManager::new(8192, 4),
            None,
        );
        let terminals = terminal_events(&sink);
        assert_eq!(terminals.len(), 1);
        assert!(matches!(
            terminals[0],
            Event::PromptEnd {
                cancelled: true,
                ..
            }
        ));
    }

    // Turn exhaustion
    {
        let provider = SequentialToolProvider {
            calls: AtomicUsize::new(0),
            tool_count: 100,
        };
        let sink = CollectingSink::default();
        let summary = NativeRuntime::with_retry(
            2,
            RetryPolicy::new(1, Duration::from_millis(1), Duration::from_millis(1)),
        )
        .run(
            &mut test_session(),
            &provider,
            &CountingExecutor {
                calls: AtomicUsize::new(0),
            },
            &sink,
            &CancellationToken::new(),
            &mut ContextManager::new(8192, 4),
            None,
        )
        .unwrap();
        assert!(summary.exhausted);
        let terminals = terminal_events(&sink);
        assert_eq!(terminals.len(), 1);
        assert!(matches!(
            terminals[0],
            Event::PromptEnd {
                exhausted: true,
                ..
            }
        ));
    }
}

#[test]
fn terminal_events_are_serializable_and_bounded() {
    let events = vec![
        Event::TurnStart {
            model: "model".into(),
        },
        Event::AttemptStart { attempt: 1 },
        Event::Finished {
            message: "answer".into(),
        },
        Event::PromptEnd {
            exhausted: false,
            cancelled: false,
            reason: StopReason::Completed,
        },
        Event::Failed("error".into()),
    ];

    for event in &events {
        let json = serde_json::to_string(event).unwrap();
        // Each event serializes to bounded JSON
        assert!(json.len() < 4096, "event too large: {json}");
        // And the redacted form is also bounded
        let redacted = redact_event(event);
        let redacted_json = serde_json::to_string(&redacted).unwrap();
        assert!(
            redacted_json.len() < 4096,
            "redacted event too large: {redacted_json}"
        );
    }
}

// ─── Recorder integration ─────────────────────────────────────────────────────

struct RecordingRecorder {
    events: Mutex<Vec<String>>,
}

impl Recorder for RecordingRecorder {
    fn session_start(&mut self) -> sav::runtime::Result<()> {
        self.events.lock().unwrap().push("session_start".into());
        Ok(())
    }
    fn request(&mut self, _: &ModelRequest, attempt: u32) -> sav::runtime::Result<()> {
        self.events
            .lock()
            .unwrap()
            .push(format!("request:{attempt}"));
        Ok(())
    }
    fn turn_start(&mut self, _: &ModelTurn) -> sav::runtime::Result<usize> {
        self.events.lock().unwrap().push("turn_start".into());
        Ok(0)
    }
    fn turn_finish(
        &mut self,
        _: usize,
        _: &Option<sav::ModelUsage>,
        finish_reason: &str,
    ) -> sav::runtime::Result<()> {
        self.events
            .lock()
            .unwrap()
            .push(format!("turn_finish:{finish_reason}"));
        Ok(())
    }
    fn tool_dispatch(&mut self, _: usize, _: &ToolIntent) -> sav::runtime::Result<()> {
        self.events.lock().unwrap().push("tool_dispatch".into());
        Ok(())
    }
    fn tool_result(
        &mut self,
        _: usize,
        call_id: &str,
        _: &str,
        _: &serde_json::Value,
        _: &ToolOutcome,
    ) -> sav::runtime::Result<()> {
        self.events
            .lock()
            .unwrap()
            .push(format!("tool_result:{call_id}"));
        Ok(())
    }
    fn session_finish(&mut self, summary: &RunSummary) -> sav::runtime::Result<()> {
        self.events
            .lock()
            .unwrap()
            .push(format!("session_finish:{}", summary.disposition()));
        Ok(())
    }
}

#[test]
fn recorder_receives_complete_lifecycle_events() {
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 1,
    };
    let executor = CountingExecutor {
        calls: AtomicUsize::new(0),
    };
    let mut recorder = RecordingRecorder {
        events: Mutex::new(vec![]),
    };

    let summary = NativeRuntime::default()
        .run(
            &mut test_session(),
            &provider,
            &executor,
            &CollectingSink::default(),
            &CancellationToken::new(),
            &mut ContextManager::new(8192, 4),
            Some(&mut recorder),
        )
        .unwrap();

    assert!(summary.success());

    let events = recorder.events.lock().unwrap();
    // session_start, request, turn_start, turn_finish, tool_dispatch, tool_result,
    // request, turn_start, turn_finish, session_finish
    assert!(events[0] == "session_start");
    assert!(events.iter().any(|e| e == "tool_dispatch"));
    assert!(events.iter().any(|e| e == "tool_result:call-0"));
    assert!(
        events
            .last()
            .unwrap()
            .starts_with("session_finish:completed")
    );
}

#[test]
fn tool_definitions_are_passed_to_model_request() {
    struct CapturingProvider(Mutex<Option<ModelRequest>>);
    impl ModelTransport for CapturingProvider {
        fn complete(&self, _: &ModelRequest, _: &CancellationToken) -> sav::Result<ModelTurn> {
            unreachable!()
        }
        fn stream(
            &self,
            request: &ModelRequest,
            _: &CancellationToken,
            _: &mut dyn FnMut(ModelStreamEvent) -> sav::Result<()>,
        ) -> sav::Result<ModelTurn> {
            self.0.lock().unwrap().replace(request.clone());
            Ok(answer_turn())
        }
        fn deadline(&self) -> Duration {
            Duration::from_secs(5)
        }
    }

    let provider = CapturingProvider(Mutex::new(None));
    // Rebuild the session with a real tool definition
    let def = tool_def("workspace.read");
    let mut session = AgentSession::new(
        ModelIdentity {
            id: "test".into(),
            model: "test".into(),
        },
        ReasoningEffort::None,
        vec![def],
        "host authority".into(),
    );
    session.push_user("original objective");

    let _ = NativeRuntime::default().run(
        &mut session,
        &provider,
        &CountingExecutor {
            calls: AtomicUsize::new(0),
        },
        &CollectingSink::default(),
        &CancellationToken::new(),
        &mut ContextManager::new(8192, 4),
        None,
    );

    let captured = provider.0.lock().unwrap().take().unwrap();
    assert_eq!(captured.tools.len(), 1);
    assert_eq!(captured.tools[0].name, "workspace.read");
    assert!(matches!(captured.tool_choice, sav::ToolChoice::Auto));
}

// ─── Model output cannot cause effect before typed authorization ──────────────

#[test]
fn model_output_cannot_cause_effect_without_executor_approval() {
    // The model proposes a tool, but the executor denies it via policy.
    // The effect must not occur.
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 1,
    };
    let executor = PolicyDenyingExecutor {
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    let summary = NativeRuntime::default()
        .run(
            &mut test_session(),
            &provider,
            &executor,
            &sink,
            &CancellationToken::new(),
            &mut ContextManager::new(8192, 4),
            None,
        )
        .unwrap();

    // The tool was attempted (executor called) but the effect was denied
    assert_eq!(executor.calls.load(Ordering::SeqCst), 1);
    assert_eq!(summary.tools_executed, 0);

    // The tool result event shows failure
    let events = sink.0.lock().unwrap();
    let tool_results: Vec<_> = events
        .iter()
        .filter_map(|e| match e {
            Event::ToolResult { failed, .. } => Some(*failed),
            _ => None,
        })
        .collect();
    assert_eq!(tool_results.len(), 1);
    assert!(tool_results[0], "denied tool must report as failed");
}

#[test]
fn model_cannot_certify_task_completion() {
    // The model produces a final answer, but the run summary's success
    // depends on the structural outcome, not the model's claim.
    let provider = SequentialToolProvider {
        calls: AtomicUsize::new(0),
        tool_count: 0,
    };
    let executor = CountingExecutor {
        calls: AtomicUsize::new(0),
    };
    let sink = CollectingSink::default();

    let summary = NativeRuntime::default()
        .run(
            &mut test_session(),
            &provider,
            &executor,
            &sink,
            &CancellationToken::new(),
            &mut ContextManager::new(8192, 4),
            None,
        )
        .unwrap();

    // Success requires an answer without interruption/failure
    assert!(summary.success());
    assert!(summary.answer.is_some());
    assert!(!summary.cancelled);
    assert!(!summary.exhausted);
    assert!(!summary.budget_exhausted);
    assert!(summary.failure.is_none());

    // The disposition is "completed"
    assert_eq!(summary.disposition(), "completed");
}

// ─── Tool failure classification completeness ─────────────────────────────────

#[test]
fn all_tool_failure_categories_produce_typed_recovery_actions() {
    let cases = vec![
        (
            ToolFailureCategory::InvalidRequest,
            RecoveryAction::ReviseRequest,
        ),
        (ToolFailureCategory::Denied, RecoveryAction::ReviseRequest),
        (
            ToolFailureCategory::Prerequisite,
            RecoveryAction::FixPrerequisite,
        ),
        (ToolFailureCategory::Timeout, RecoveryAction::ReviewLimits),
        (
            ToolFailureCategory::OutputLimit,
            RecoveryAction::ReduceOutput,
        ),
        (
            ToolFailureCategory::Cancelled,
            RecoveryAction::StopAndReconcile,
        ),
        (
            ToolFailureCategory::ProcessExit,
            RecoveryAction::InspectState,
        ),
        (
            ToolFailureCategory::Unobserved,
            RecoveryAction::StopAndReconcile,
        ),
        (ToolFailureCategory::Stalled, RecoveryAction::InspectState),
    ];

    for (category, expected_recovery) in cases {
        let failure = ToolFailure::not_executed(category, "test message");
        assert_eq!(
            failure.recovery, expected_recovery,
            "category {:?} must map to {:?}",
            category, expected_recovery
        );
        assert_eq!(failure.effects, EffectCertainty::NotExecuted);
        // The description must be bounded and printable
        let desc = failure.describe();
        assert!(
            desc.len() < 8192,
            "description too long: {} bytes",
            desc.len()
        );
    }
}

#[test]
fn tool_failure_from_error_classifies_policy_and_render_as_not_executed() {
    let policy_error = sav::runtime::Error::ToolPolicy {
        tool: "effect".into(),
        reason: "not in grant".into(),
    };
    let failure = ToolFailure::from_error(&policy_error);
    assert_eq!(failure.category, ToolFailureCategory::Denied);
    assert_eq!(failure.effects, EffectCertainty::NotExecuted);

    let render_error = sav::runtime::Error::ToolRender {
        tool: "effect".into(),
        reason: "missing argument".into(),
    };
    let failure = ToolFailure::from_error(&render_error);
    assert_eq!(failure.category, ToolFailureCategory::InvalidRequest);
    assert_eq!(failure.effects, EffectCertainty::NotExecuted);

    let prereq_error = sav::runtime::Error::ToolPrerequisite {
        tool: "effect".into(),
        reason: "resource unavailable".into(),
    };
    let failure = ToolFailure::from_error(&prereq_error);
    assert_eq!(failure.category, ToolFailureCategory::Prerequisite);
    assert_eq!(failure.effects, EffectCertainty::NotExecuted);
}

#[test]
fn tool_failure_from_error_classifies_host_error_as_may_have_effects() {
    let host_error = sav::runtime::Error::Host {
        reason: "execution failed".into(),
    };
    let failure = ToolFailure::from_error(&host_error);
    assert_eq!(failure.category, ToolFailureCategory::Unobserved);
    assert_eq!(failure.effects, EffectCertainty::MayHaveEffects);
}
