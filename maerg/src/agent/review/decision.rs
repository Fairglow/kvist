use std::fmt::Write as _;

use serde::Serialize;
use serde_json::{Value, json};

use crate::{KvistError, Result, authoring::decision as proposal};

const MAX_PROPOSALS: usize = 8;
const MAX_DECISION_BYTES: usize = 2048;
const FIELDS: [&str; 4] = ["summary", "why", "alternatives", "recommendation"];

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(super) struct ReviewDecision {
    summary: String,
    why: String,
    alternatives: Vec<Alternative>,
    recommendation: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct Alternative {
    action: String,
    consequence: String,
}

pub(super) fn schema() -> Value {
    json!({
        "type":"object",
        "properties":{
            "summary":{"type":"string","description":"The specific question the human must decide."},
            "why":{"type":"string","description":"Explain why human authority is required and what is unresolved in the evidence."},
            "alternatives":proposal::alternatives_schema(),
            "recommendation":{"type":"string","description":"Recommend one action and explain why."}
        },
        "required":FIELDS,
        "additionalProperties":false
    })
}

impl ReviewDecision {
    pub(super) fn validate(
        mut payload: Value,
        redactions: &[String],
    ) -> std::result::Result<Self, String> {
        super::super::live::redact_values(&mut payload, redactions);
        let object = payload.as_object().ok_or("`decision` must be an object")?;
        if object.keys().any(|key| !FIELDS.contains(&key.as_str())) {
            return Err("unexpected field in `decision`".into());
        }
        let field = |key| {
            let value = proposal::text(object, key, MAX_DECISION_BYTES)?.trim();
            if choice_key(value).is_empty() {
                return Err(format!("`{key}` must contain text after redaction"));
            }
            Ok(value)
        };
        let summary = field("summary")?;
        let why = field("why")?;
        let recommendation = field("recommendation")?;
        let alternatives = proposal::alternatives(object)?;
        let mut actions = Vec::with_capacity(alternatives.len());
        let mut consequences = Vec::with_capacity(alternatives.len());
        for (action, consequence) in &alternatives {
            let action = choice_key(action);
            let consequence = choice_key(consequence);
            if action.is_empty() || consequence.is_empty() {
                return Err("each alternative needs a concrete action and consequence".into());
            }
            if actions.contains(&action) || consequences.contains(&consequence) {
                return Err("alternatives must have distinct actions and consequences".into());
            }
            actions.push(action);
            consequences.push(consequence);
        }
        let decision = Self {
            summary: summary.to_owned(),
            why: why.to_owned(),
            recommendation: recommendation.to_owned(),
            alternatives: alternatives
                .into_iter()
                .map(|(action, consequence)| Alternative {
                    action: action.trim().to_owned(),
                    consequence: consequence.trim().to_owned(),
                })
                .collect(),
        };
        if decision.markdown().len() > MAX_DECISION_BYTES {
            return Err(format!(
                "decision exceeds the {MAX_DECISION_BYTES}-byte bound"
            ));
        }
        Ok(decision)
    }

    pub(super) fn markdown(&self) -> String {
        let mut out = format!(
            "### {}\n\n**Why human input is needed:** {}\n\n**Alternatives**\n",
            self.summary, self.why
        );
        for (index, alternative) in self.alternatives.iter().enumerate() {
            let _ = write!(
                out,
                "\n{}. **{}**\n\n   {}\n",
                index + 1,
                alternative.action,
                alternative.consequence
            );
        }
        let _ = write!(out, "\n**Recommendation:** {}\n", self.recommendation);
        out
    }
}

fn choice_key(text: &str) -> String {
    text.split("[REDACTED]")
        .flat_map(str::chars)
        .filter(|character| character.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(super) fn retain(
    retained: &mut Vec<ReviewDecision>,
    decisions: Vec<ReviewDecision>,
) -> Result<()> {
    for decision in decisions {
        if retained.contains(&decision) {
            continue;
        }
        if retained.len() == MAX_PROPOSALS {
            return Err(KvistError::AgentEvidenceFailed {
                reason: format!(
                    "independent review exceeded its {MAX_PROPOSALS} distinct decision proposal bound; no proposal was silently dropped"
                ),
            });
        }
        retained.push(decision);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn payload() -> Value {
        json!({
            "summary":"Which format should callers receive?",
            "why":"The supported migration period is a product choice.",
            "alternatives":[
                {"action":"Keep both formats","consequence":"Maintains compatibility during migration."},
                {"action":"Replace the old format","consequence":"Existing callers must migrate immediately."}
            ],
            "recommendation":"Keep both formats so callers can migrate incrementally."
        })
    }

    #[test]
    fn rejects_equivalent_and_redacted_alternatives() {
        let mut duplicate_action = payload();
        duplicate_action["alternatives"][1]["action"] = json!(" KEEP  BOTH formats! ");
        let mut duplicate_consequence = payload();
        duplicate_consequence["alternatives"][1]["consequence"] =
            json!("Maintains compatibility during migration");
        let mut hidden_action = payload();
        hidden_action["alternatives"][1]["action"] = json!("private identifying text");
        let mut unbounded = payload();
        unbounded["why"] = json!("x".repeat(MAX_DECISION_BYTES));
        for invalid in [
            duplicate_action,
            duplicate_consequence,
            hidden_action,
            unbounded,
            json!("See the report for the decision."),
        ] {
            assert!(
                ReviewDecision::validate(invalid, &["private identifying text".into()]).is_err()
            );
        }
        assert!(ReviewDecision::validate(payload(), &[]).is_ok());
    }
}
