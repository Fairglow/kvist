//! Validation and presentation of model-authored requests for arbitration.

use std::fmt::Write as _;

use sav::{ToolDefinition, ToolIntent};
use serde_json::{Map, Value, json};

use super::{MAX_DECISION_BYTES, MAX_PATCH_BYTES, ProposedDecision, ReadOutcome, ReadRecord};

const NAME: &str = "propose_decision";
const DOCUMENTS: [&str; 4] = ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md", "TODOS.yaml"];
const MAX_REFERENCE_BYTES: usize = 256;
const MIN_ALTERNATIVES: usize = 2;
const MAX_ALTERNATIVES: usize = 4;
const REQUIRED: [&str; 5] = [
    "summary",
    "intent_reference",
    "why",
    "alternatives",
    "recommendation",
];

pub(super) fn definition() -> ToolDefinition {
    ToolDefinition {
        name: NAME.to_owned(),
        description: "Pause only for a material choice that local intent does not settle and \
            that you cannot safely make. Do not use this for clarification of routine work, \
            progress or completion. Use `report_result` when work is ready for verification."
            .to_owned(),
        parameters: json!({
            "type":"object",
            "properties":{
                "summary":{"type":"string","description":"State the specific question the human must decide."},
                "intent_reference":{
                    "type":"string","maxLength":MAX_REFERENCE_BYTES,
                    "description":"Cite local intent as REQUIREMENTS.md#section, CONTRACT.md#section, DESIGN.md#section, or TODOS.yaml#task-id."
                },
                "why":{
                    "type":"string",
                    "description":"Explain what the cited intent leaves unresolved, the material impact, and why no authorized path can continue. Distinguish facts from assumptions."
                },
                "alternatives":alternatives_schema(),
                "recommendation":{"type":"string","description":"Recommend one alternative and explain why."},
                "patch":{"type":"string","description":"Optional proposed draft. It is never applied by this tool."}
            },
            "required":REQUIRED,"additionalProperties":false
        }),
    }
}

pub(crate) fn alternatives_schema() -> Value {
    json!({
        "type":"array","minItems":MIN_ALTERNATIVES,"maxItems":MAX_ALTERNATIVES,
        "items":{
            "type":"object",
            "properties":{
                "action":{"type":"string","description":"One distinct viable action."},
                "consequence":{"type":"string","description":"Its tradeoffs and effect on expected behavior or guarantees."}
            },
            "required":["action","consequence"],"additionalProperties":false
        }
    })
}

pub(super) fn validate(intent: &ToolIntent) -> Result<ProposedDecision, String> {
    let args = intent
        .arguments
        .as_object()
        .ok_or("arguments must be a JSON object")?;
    if args.contains_key("_malformed_arguments_error") {
        return Err("arguments were malformed or truncated; send a smaller, valid object".into());
    }
    let summary = text(args, "summary", MAX_DECISION_BYTES)?;
    let reference = text(args, "intent_reference", MAX_REFERENCE_BYTES)?.trim();
    if !reference
        .split_once('#')
        .is_some_and(|(document, section)| {
            DOCUMENTS.contains(&document)
                && !section.trim().is_empty()
                && !section.contains('#')
                && !section.chars().any(char::is_control)
        })
    {
        return Err(
            "`intent_reference` must cite a local intent document and #section or #task-id".into(),
        );
    }
    let why = text(args, "why", MAX_DECISION_BYTES)?;
    let alternatives = alternatives(args)?;
    let recommendation = text(args, "recommendation", MAX_DECISION_BYTES)?;
    if args
        .keys()
        .any(|key| !REQUIRED.contains(&key.as_str()) && key != "patch")
    {
        return Err("unexpected field; use only the advertised parameters".into());
    }
    let patch = args
        .get("patch")
        .map(|_| text(args, "patch", MAX_PATCH_BYTES))
        .transpose()?;

    let mut brief = format!(
        "## Relevant intent\n\n`{reference}`\n\n## Why work cannot continue\n\n{why}\n\n## Alternatives\n"
    );
    for (index, (action, consequence)) in alternatives.into_iter().enumerate() {
        let _ = write!(brief, "\n### {}. {action}\n\n{consequence}\n", index + 1);
    }
    let _ = write!(brief, "\n## Recommendation\n\n{recommendation}");
    if brief.len() > MAX_DECISION_BYTES {
        return Err(format!(
            "decision brief exceeds the {MAX_DECISION_BYTES}-byte bound"
        ));
    }
    Ok(ProposedDecision {
        call_id: intent.id.clone(),
        summary: summary.to_owned(),
        why: brief,
        patch: patch.map(str::to_owned),
    })
}

pub(super) fn revision(intent: &ToolIntent, reason: &str) -> ReadRecord {
    ReadRecord {
        outcome: ReadOutcome::DecisionRevision,
        call_id: intent.id.clone(),
        tool: NAME.to_owned(),
        path: "decision-revision".to_owned(),
        content: format!(
            "Decision not surfaced: {reason}. No writes or acquisitions from this turn ran. \
             A free-form status note is not a decision. If local intent already settles this or \
             it is routine work, continue within the approved task and resubmit only needed \
             actions. If the work already meets the task, report the result as plain text \
             without tool calls so Kvist can verify it. If human input really is required, \
             state the choice, supply `intent_reference`, explain why authorized work cannot \
             proceed, give distinct `alternatives` with consequences, and recommend one with a \
             rationale."
        ),
    }
}

pub(crate) fn alternatives(args: &Map<String, Value>) -> Result<Vec<(&str, &str)>, String> {
    let items = args
        .get("alternatives")
        .and_then(Value::as_array)
        .filter(|items| (MIN_ALTERNATIVES..=MAX_ALTERNATIVES).contains(&items.len()))
        .ok_or_else(|| format!("`alternatives` must give {MIN_ALTERNATIVES} to {MAX_ALTERNATIVES} distinct actions and their consequences"))?;
    let mut seen = Vec::with_capacity(items.len());
    items
        .iter()
        .map(|item| {
            let item = item
                .as_object()
                .ok_or("each alternative must be an object with `action` and `consequence`")?;
            let action = text(item, "action", MAX_DECISION_BYTES)?;
            let consequence = text(item, "consequence", MAX_DECISION_BYTES)?;
            if item.len() != 2 {
                return Err("an alternative must contain only `action` and `consequence`".into());
            }
            let key = action
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .to_lowercase();
            if seen.contains(&key) {
                return Err("`alternatives` must describe distinct actions".into());
            }
            seen.push(key);
            Ok((action, consequence))
        })
        .collect()
}

pub(crate) fn text<'a>(
    object: &'a Map<String, Value>,
    field: &str,
    bound: usize,
) -> Result<&'a str, String> {
    let value = object
        .get(field)
        .and_then(Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .ok_or_else(|| format!("`{field}` must be a nonblank string"))?;
    if value.len() > bound {
        return Err(format!("`{field}` exceeds the {bound}-byte bound"));
    }
    Ok(value)
}
