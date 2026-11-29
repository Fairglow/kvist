use sav::{
    ModelMessage, ModelRequest, ModelTurn,
    runtime::{ContextManager, context::estimate_request},
};

const MIN_RESULT_BYTES: usize = 512;
const MAX_READ_PAGE_BYTES: usize = 32 * 1024;
const FOLLOW_UP_MARGIN_TOKENS: usize = 256;
// Includes Sav's process status line and room for a numbered continuation.
const READ_PREVIEW_OVERHEAD: usize = 256;

fn encoded_bytes(text: &str) -> usize {
    serde_json::json!(text).to_string().len()
}

pub(super) fn read_preview(content: String, result_bytes: usize) -> String {
    let budget = result_bytes.saturating_sub(READ_PREVIEW_OVERHEAD);
    if content.len() <= budget / 6 || encoded_bytes(&content) <= budget {
        return content;
    }
    let Some((header, body)) = content.split_once('\n') else {
        return content;
    };
    let Some((file, range)) = header.rsplit_once(" (showing lines ") else {
        return content;
    };
    let Some((from, to, total)) = range.split_once(" of ").and_then(|(range, tail)| {
        let (from, to) = range.split_once("..=")?;
        let (total, _) = tail.split_once(')')?;
        Some((
            from.parse::<usize>().ok()?,
            to.parse::<usize>().ok()?,
            total.parse::<usize>().ok()?,
        ))
    }) else {
        return content;
    };
    if from == 0 || from > to || to > total {
        return content;
    }
    let mut remaining = budget.saturating_sub(encoded_bytes(header));
    let mut bytes = 0;
    let mut lines = 0;
    for line in body.split_inclusive('\n') {
        let cost = encoded_bytes(line);
        if !line.ends_with('\n') || cost > remaining {
            break;
        }
        remaining -= cost;
        bytes += line.len();
        lines += 1;
    }
    if lines == 0 {
        return format!(
            "No complete file line fit in this response. Retry this path alone with `start_line={from}` \
             or use a focused literal search."
        );
    }
    let Some(next) = from.checked_add(lines) else {
        return content;
    };
    let last = next - 1;
    format!(
        "{file} (showing lines {from}..={last} of {total}) — call read_file with the same path and start_line={next} to read more\n{}",
        &body[..bytes]
    )
}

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
    fn narrow_read_preview_uses_the_actual_delivered_range_and_cursor() {
        let page = format!(
            "File: src/catalog.rs (showing lines 12..=14 of 14)\n{:>6}\t{}\n{:>6}\t{}\n{:>6}\t{}\n",
            12,
            "\"\\".repeat(34),
            13,
            "\"\\".repeat(34),
            14,
            "\"\\".repeat(34),
        );
        let preview = read_preview(page.clone(), 512);
        assert!(preview.contains("showing lines 12..=12 of 14"));
        assert!(preview.contains("start_line=13"));
        assert_eq!(preview.lines().count(), 2);
        assert_eq!(preview.lines().nth(1), page.lines().nth(1));
        assert!(encoded_bytes(&preview) <= 512 - 128);
        assert_eq!(read_preview(page.clone(), 4096), page);
    }

    #[test]
    fn narrow_read_preview_reports_when_no_complete_line_fits() {
        let page = format!(
            "File: src/catalog.rs (showing lines 12..=12 of 14)\n    12\t{}\n",
            "a".repeat(512)
        );
        let preview = read_preview(page, 512);
        assert!(preview.contains("No complete file line fit"));
        assert!(preview.contains("start_line=12"));
        assert!(!preview.contains("showing lines"));
    }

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
