use sav::{ToolDefinition, ToolIntent};
use serde::{Deserialize, Serialize};
use serde_json::json;

pub(super) const NAME: &str = "request_information";
const NEED_BYTES: usize = 512;
const CHECKED_BYTES: usize = 1024;
const UNBLOCKS_BYTES: usize = 512;
const EXAMPLE: &str = r#"Example: {"need":"Which fixture describes the public output?","checked":"Read CONTRACT.md","unblocks":"Write the named public test"}"#;

/// Advisory request for a prerequisite the agent cannot obtain in its current scope.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InformationRequest {
    pub(crate) need: String,
    pub(crate) checked: String,
    pub(crate) unblocks: String,
}

pub(super) fn definition() -> ToolDefinition {
    ToolDefinition {
        name: NAME.into(),
        description: "Call alone to pause for one missing fact, artifact or readable location \
            after focused checks. Say what the answer would let you do next."
            .into(),
        parameters: json!({
            "type":"object","additionalProperties":false,
            "required":["need","checked","unblocks"],
            "properties":{
                "need":{"type":"string","minLength":1,"maxLength":NEED_BYTES,
                    "description":"One exact question, artifact or readable location needed."},
                "checked":{"type":"string","minLength":1,"maxLength":CHECKED_BYTES,
                    "description":"What you already checked using approved tools."},
                "unblocks":{"type":"string","minLength":1,"maxLength":UNBLOCKS_BYTES,
                    "description":"The specific next action the answer would enable."}
            }
        }),
    }
}

impl InformationRequest {
    pub(super) fn parse(intent: &ToolIntent) -> Result<Self, String> {
        let mut request: Self = serde_json::from_value(intent.arguments.clone()).map_err(|_| {
            format!("Supply exactly the strings `need`, `checked`, and `unblocks`. {EXAMPLE}")
        })?;
        for (field, value, limit) in [
            ("need", &mut request.need, NEED_BYTES),
            ("checked", &mut request.checked, CHECKED_BYTES),
            ("unblocks", &mut request.unblocks, UNBLOCKS_BYTES),
        ] {
            if value.len() > limit || value.trim().is_empty() || value.chars().any(char::is_control)
            {
                return Err(format!(
                    "`{field}` must be nonblank, on one line, and at most {limit} bytes. {EXAMPLE}"
                ));
            }
            *value = value.trim().to_owned();
        }
        Ok(request)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiline_checked_feedback_contains_a_valid_replacement_shape() {
        let intent = |arguments| ToolIntent {
            id: "information".into(),
            provider_id: None,
            name: NAME.into(),
            arguments,
        };
        let error = InformationRequest::parse(&intent(json!({
            "need": "Which fixture describes the public output?",
            "checked": "Read CONTRACT.md\nRead REQUIREMENTS.md",
            "unblocks": "Write the named public test"
        })))
        .unwrap_err();
        assert!(error.contains("`checked` must be nonblank, on one line"));
        let example = error.split_once("Example: ").unwrap().1;
        InformationRequest::parse(&intent(serde_json::from_str(example).unwrap())).unwrap();
    }
}
