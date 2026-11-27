use sav::{
    ModelMessage, ModelRequest, ModelTurn,
    runtime::{ContextManager, context::estimate_request},
};

const MIN_RESULT_BYTES: usize = 512;
const MAX_READ_PAGE_BYTES: usize = 32 * 1024;
const FOLLOW_UP_MARGIN_TOKENS: usize = 256;

pub(super) struct TooLarge {
    pub(super) reason: String,
    pub(super) fits_fresh: bool,
}

/// Fit a complete group with bounded response slots before dispatching any call.
pub(super) fn page_budget(
    request: &ModelRequest,
    fresh: &ModelRequest,
    turn: &ModelTurn,
    context: &ContextManager,
    reserve: u32,
) -> Result<usize, TooLarge> {
    if turn.tool_intents.is_empty() {
        return Ok(MAX_READ_PAGE_BYTES);
    }
    let append = |request: &mut ModelRequest| {
        request.max_output_tokens = Some(reserve);
        request.messages.push(ModelMessage::Assistant {
            text: turn.text.clone(),
            tool_intents: turn.tool_intents.clone(),
        });
        for intent in &turn.tool_intents {
            request.messages.push(ModelMessage::ToolResult {
                call_id: intent.id.clone(),
                name: intent.name.clone(),
                content: "x".repeat(MIN_RESULT_BYTES),
            });
        }
    };
    let mut follow_up = request.clone();
    append(&mut follow_up);
    let limit = context.limit_tokens();
    let output = reserve as usize;
    let spare = |request: &ModelRequest| {
        limit
            .saturating_sub(output)
            .saturating_sub(estimate_request(request))
    };
    if estimate_request(&follow_up).saturating_add(output) > limit
        && let Err(error) = context.clone().prepare(&mut follow_up, reserve)
    {
        let mut candidate = fresh.clone();
        append(&mut candidate);
        let fresh_input = estimate_request(&candidate);
        let fits_fresh = fresh_input.saturating_add(output) <= limit;
        return Err(TooLarge {
            reason: format!(
                "The proposed tool batch does not fit the current context: {error}. \
                 The batch with no prior history needs about {fresh_input} input tokens \
                 plus {reserve} reserved output tokens (limit {limit}). No call ran."
            ),
            fits_fresh,
        });
    }
    let extra = spare(&follow_up).saturating_sub(FOLLOW_UP_MARGIN_TOKENS);
    // One encoded byte per spare estimated token is deliberately conservative.
    Ok((MIN_RESULT_BYTES + extra / turn.tool_intents.len()).min(MAX_READ_PAGE_BYTES))
}

#[cfg(test)]
mod tests {
    use super::*;
    use sav::{FinishReason, LocalModelProvider, ToolChoice, ToolIntent};

    #[test]
    fn oversized_batch_distinguishes_narrowing_from_a_fresh_handoff() {
        let fresh = ModelRequest {
            model: "fixture".into(),
            messages: vec![ModelMessage::User("Original task".into())],
            tools: Vec::new(),
            tool_choice: ToolChoice::Auto,
            reasoning_effort: None,
            output_schema: None,
            max_output_tokens: None,
        };
        let mut current = fresh.clone();
        current
            .messages
            .push(ModelMessage::User("extra context ".repeat(600)));
        let proposal = |bytes| ModelTurn {
            text: String::new(),
            reasoning: None,
            tool_intents: vec![ToolIntent {
                id: "edit-1".into(),
                provider_id: None,
                name: "write_file".into(),
                arguments: serde_json::json!({"content":"x".repeat(bytes)}),
            }],
            finish_reason: FinishReason::ToolCalls,
            provider: LocalModelProvider::LlamaServer,
            model: "fixture".into(),
            response_id: None,
            provider_request_id: None,
            usage: None,
            timings: None,
        };
        let context = ContextManager::new(4096, 4);
        let fits_fresh = page_budget(&current, &fresh, &proposal(8000), &context, 512)
            .expect_err("cannot fit with current history");
        assert!(fits_fresh.fits_fresh);
        let too_large = page_budget(&current, &fresh, &proposal(18000), &context, 512)
            .expect_err("cannot fit in any context at this limit");
        assert!(!too_large.fits_fresh);
    }
}
