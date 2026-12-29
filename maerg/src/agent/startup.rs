use sav::{CancellationToken, ModelRequest, registry::NativeModel, runtime::ContextManager};
use serde_json::json;

use super::{LiveRun, TurnBudget, redact_bounded};
use crate::{KvistError, Result};
use std::time::Duration;

const MIN_CONTEXT_TOKENS: usize = 65_536;
const CAPACITY_ATTEMPTS: u8 = 2;

fn capacity_deadline(budget: &TurnBudget) -> Duration {
    Duration::from_secs(1).min(budget.remaining() / 10)
}

fn check_capacity(
    native: &NativeModel,
    live: &LiveRun,
    limit: usize,
    provenance: &'static str,
) -> Result<()> {
    if limit < MIN_CONTEXT_TOKENS {
        let error = KvistError::AgentContextTooSmall {
            model: native.model.clone(),
            endpoint: native.base_url.clone(),
            limit,
            provenance,
            minimum: MIN_CONTEXT_TOKENS,
        };
        live.record(
            &json!({"type":"capacity_rejected","data":{
                "context_limit":limit,"source":provenance,
                "minimum":MIN_CONTEXT_TOKENS,"notice":error.to_string()
            }}),
            true,
        )?;
        return Err(error);
    }
    Ok(())
}

pub(super) fn model_context(
    native: &NativeModel,
    initial_request: &ModelRequest,
    budget: &TurnBudget,
    cancellation: &CancellationToken,
    live: &LiveRun,
    redactions: &[String],
) -> Result<(ContextManager, u32)> {
    let mut provider_limit = None;
    for attempt in 1..=CAPACITY_ATTEMPTS {
        budget.model_deadline(cancellation)?;
        let deadline = capacity_deadline(budget);
        let transport = native.transport_bounded(deadline, 1024 * 1024)?;
        live.record(
            &json!({"type":"capacity_probe","data":{
                "model":native.model,"endpoint":native.base_url,
                "deadline_ms":deadline.as_millis(),"optional":true,
                "phase":"startup","attempt":attempt,"max_attempts":CAPACITY_ATTEMPTS,
                "configured_hint":native.context_limit
            }}),
            true,
        )?;
        let result = transport.context_limit(&native.model, cancellation);
        budget.model_deadline(cancellation)?;
        let reason = match result {
            Ok(Some(limit)) => {
                provider_limit = Some(limit);
                break;
            }
            Ok(None) => "selected-model serving capacity was not advertised".to_owned(),
            Err(error) if error.is_optional_capacity_unavailable() => error.to_string(),
            Err(error) => {
                return Err(KvistError::AgentModelRequestFailed {
                    reason: format!(
                        "optional capacity discovery for model `{}` at {} failed; invalid metadata, authorization and cancellation errors cannot select a provisional budget",
                        native.model, native.base_url,
                    ),
                    source: error,
                });
            }
        };
        let action = if attempt < CAPACITY_ATTEMPTS {
            "retry discovery"
        } else if native.context_limit.is_some() {
            "use configured hint"
        } else {
            "use provisional working budget"
        };
        live.record(
            &json!({"type":"capacity_unavailable","data":{
                "reason":redact_bounded(&reason,redactions,1024),
                "attempt":attempt,"action":action
            }}),
            true,
        )?;
        if attempt == CAPACITY_ATTEMPTS {
            let fallback = native.context_limit.map_or_else(
                || "using a provisional local budget; set context_limit to the actual serving window if known".into(),
                |limit| format!("using the selected profile's configured {limit}-token hint"),
            );
            blad::diagnostic!(
                "{}",
                redact_bounded(
                    &format!(
                        "Warning: serving capacity is unknown ({reason}); {fallback}. This is not a confirmed server limit."
                    ),
                    redactions,
                    2048,
                )
            );
        }
    }

    let known_limit = provider_limit.or(native.context_limit);
    let source = if provider_limit.is_some() {
        "provider"
    } else if native.context_limit.is_some() {
        "configuration"
    } else {
        "provisional"
    };
    let reserve = native
        .response_reserve
        .unwrap_or_else(|| known_limit.map_or(32768, |limit| (limit / 4).clamp(1, 32768) as u32));
    let mut initial_request = initial_request.clone();
    initial_request.max_output_tokens = Some(reserve);
    let estimated_input = sav::runtime::context::estimate_request(&initial_request);
    let limit = match known_limit {
        Some(limit) => limit,
        None => provisional_limit(estimated_input, reserve)?,
    };
    live.record(
        &json!({"type":"model_budget","data":{
            "context_limit":limit,"response_reserve":reserve,"source":source,
            "serving_capacity_known":source == "provider",
            "configured_hint":native.context_limit,
            "estimated_initial_input_tokens":estimated_input,
            "remaining_ms":budget.remaining_limit().map(|left| left.as_millis())
        }}),
        true,
    )?;
    check_capacity(native, live, limit, source)?;
    let mut context = ContextManager::new(limit, 4);
    context.set_serving_policy(
        native.context_limit.map(|limit| (limit, "configuration")),
        source,
        native.response_reserve.is_none(),
        false,
    );
    Ok((context, reserve))
}

pub(super) fn reprobe_capacity(
    native: &NativeModel,
    context: &mut ContextManager,
    reserve: u32,
    budget: &TurnBudget,
    cancellation: &CancellationToken,
    live: &LiveRun,
    phase: &'static str,
) -> Result<u32> {
    budget.model_deadline(cancellation)?;
    let deadline = capacity_deadline(budget);
    let transport = native.transport_bounded(deadline, 1024 * 1024)?;
    let previous = context.limit_tokens();
    live.record(
        &json!({"type":"capacity_probe","data":{
            "model":native.model,"endpoint":native.base_url,
            "deadline_ms":deadline.as_millis(),"optional":true,"phase":phase
        }}),
        true,
    )?;
    let refreshed =
        context.refresh_serving(&transport, &native.model, cancellation, deadline, reserve);
    budget.model_deadline(cancellation)?;
    if let Err(sav::runtime::Error::ServingReserve { limit, .. }) = &refreshed {
        check_capacity(native, live, *limit, "provider")?;
    }
    let reserve = refreshed?;
    let limit = context.limit_tokens();
    let source = context.capacity_source();
    live.record(
        &json!({"type":"capacity_refresh","data":{
            "previous_context_limit":previous,"context_limit":limit,
            "response_reserve":reserve,"source":source,"phase":phase
        }}),
        true,
    )?;
    live.present(&json!({"type":"workspace_context","data":{"limit":limit,"source":source}}));
    check_capacity(native, live, limit, source)?;
    if source == "provider" {
        blad::diagnostic!("Serving capacity confirmed after inference: {limit} tokens.");
    } else {
        blad::diagnostic!(
            "Serving capacity is still unavailable after inference; keeping the {limit}-token local budget ({source})."
        );
    }
    Ok(reserve)
}

fn provisional_limit(estimated_input: usize, reserve: u32) -> Result<usize> {
    let required = estimated_input
        .saturating_add(reserve as usize)
        .saturating_add(8192);
    if required > 1_048_576 {
        return Err(sav::runtime::Error::Config {
            path: None,
            reason: "initial request, output reserve and 8192-token history headroom exceed the provisional working-budget ceiling of 1048576 tokens; reduce selected intent or configure the actual serving context_limit".into(),
        }
        .into());
    }
    Ok(required.max(MIN_CONTEXT_TOKENS))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sav::{LocalModelProvider, ModelMessage, ToolChoice};

    fn request(text: String) -> ModelRequest {
        ModelRequest {
            model: "fixture".into(),
            messages: vec![ModelMessage::User(text)],
            tools: vec![],
            tool_choice: ToolChoice::None,
            reasoning_effort: None,
            output_schema: None,
            max_output_tokens: None,
        }
    }

    #[test]
    fn cancellation_expiry_and_recording_failure_cannot_select_provisional_operation() {
        let directory = tempfile::tempdir().unwrap();
        let live = LiveRun::create(
            &directory.path().join("events.jsonl"),
            "fixture",
            "fixture",
            "fixture",
            &[],
        )
        .unwrap();
        let native = NativeModel::new(
            LocalModelProvider::LlamaServer,
            "http://127.0.0.1:1".into(),
            "fixture".into(),
        );
        for cancelled in [false, true] {
            let token = CancellationToken::new();
            if cancelled {
                token.cancel();
            }
            let error = model_context(
                &native,
                &request("task".into()),
                &TurnBudget::new(Duration::ZERO),
                &token,
                &live,
                &[],
            )
            .unwrap_err();
            assert!(if cancelled {
                matches!(error, KvistError::Sav(sav::Error::ModelTransportCancelled))
            } else {
                matches!(error, KvistError::Sav(sav::Error::ModelTransportTimedOut))
            });
        }
        live.finish("failed").unwrap();
        let error = model_context(
            &native,
            &request("task".into()),
            &TurnBudget::new(Duration::from_secs(5)),
            &CancellationToken::new(),
            &live,
            &[],
        )
        .unwrap_err();
        assert!(matches!(
            error,
            KvistError::Sav(sav::Error::Observation { .. })
        ));
    }

    #[test]
    fn provisional_budget_hard_ceiling_never_truncates_irreducible_input() {
        let directory = tempfile::tempdir().unwrap();
        let live = LiveRun::create(
            &directory.path().join("events.jsonl"),
            "fixture",
            "fixture",
            "fixture",
            &[],
        )
        .unwrap();
        let initial = request("x".repeat(4 * 1_048_576));
        let native = NativeModel::new(
            LocalModelProvider::LlamaServer,
            "http://127.0.0.1:1".into(),
            "fixture".into(),
        );
        let before = initial.clone();
        let error = model_context(
            &native,
            &initial,
            &TurnBudget::new(Duration::from_secs(5)),
            &CancellationToken::new(),
            &live,
            &[],
        )
        .unwrap_err();
        assert!(error.to_string().contains("history headroom"));
        assert_eq!(initial, before);
    }

    #[test]
    fn provisional_budget_preserves_headroom_at_the_exact_ceiling() {
        assert_eq!(provisional_limit(100, 8192).unwrap(), 65_536);
        assert_eq!(
            provisional_limit(1_048_576 - 16384, 8192).unwrap(),
            1_048_576
        );
        assert!(provisional_limit(1_048_576 - 16384 + 1, 8192).is_err());
        assert!(provisional_limit(usize::MAX, 8192).is_err());
    }
}
