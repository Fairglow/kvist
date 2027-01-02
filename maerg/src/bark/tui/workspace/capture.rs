use std::process::ExitStatus;

use serde_json::{Value, json};

use crate::krona::journal::{self, Disposition};

pub(super) const RESULT_BYTES: usize = 8 * 1024;

#[derive(Default)]
pub(super) struct CommandCapture {
    records: Vec<Value>,
    bytes: usize,
    omitted: bool,
    pub(super) outcome: Option<Disposition>,
    pub(super) operator_input: bool,
}

impl CommandCapture {
    pub(super) fn record_parser_response(
        &mut self,
        value: &Value,
        redactions: &[String],
        success: bool,
    ) {
        self.record(value, redactions);
        self.outcome = Some(if success {
            Disposition::Success
        } else {
            Disposition::Failure
        });
    }

    pub(super) fn record(&mut self, value: &Value, redactions: &[String]) {
        if self.omitted {
            return;
        }
        let projection = decision_options(value, redactions);
        let size = projection.as_ref().unwrap_or(value).to_string().len();
        let framing = match self.records.len() {
            0 => 0,
            1 => 3, // opening and closing brackets and the first comma
            _ => 1,
        };
        self.bytes += framing + size;
        if self.bytes > RESULT_BYTES {
            self.records.clear();
            self.omitted = true;
        } else {
            self.records
                .push(projection.unwrap_or_else(|| value.clone()));
        }
    }

    pub(super) fn observe(&mut self, status: ExitStatus, cancelled: bool, failed_capture: bool) {
        self.outcome = Some(if failed_capture {
            Disposition::Unknown
        } else if cancelled {
            Disposition::Cancelled
        } else if status.success() {
            Disposition::Success
        } else if status.code().is_none() {
            Disposition::Unknown
        } else {
            Disposition::Failure
        });
    }

    pub(super) fn take_result(&mut self) -> Value {
        if self.omitted {
            return json!({"omitted": "Command result exceeds the workspace bound; inspect Bark"});
        }
        match self.records.len() {
            0 => json!({"omitted": "No structured command result was returned"}),
            1 => self.records.remove(0),
            _ => Value::Array(std::mem::take(&mut self.records)),
        }
    }
}

fn decision_options(value: &Value, redactions: &[String]) -> Option<Value> {
    let details = &value["result"]["details"];
    let alternatives = &details["alternatives"];
    if value["status"] != "success"
        || value["command"] != "decision"
        || !alternatives["options"].is_array()
    {
        return None;
    }
    let mut projected = json!({
        "status": "success",
        "command": "decision",
        "component_dir": value["component_dir"],
        "result": {"details": {
            "task_id": details["task_id"],
            "alternatives": alternatives,
        }},
    });
    // Redact whole strings before taking excerpts so a partial secret cannot escape masking.
    journal::redact_result(&mut projected, redactions);
    if projected.to_string().len() <= RESULT_BYTES {
        return Some(projected);
    }

    let mut limit = 1024;
    loop {
        let alternatives = &mut projected["result"]["details"]["alternatives"];
        alternatives["truncated"] = true.into();
        excerpt(&mut alternatives["summary"], limit);
        for option in alternatives["options"].as_array_mut().into_iter().flatten() {
            for field in ["title", "consequences", "recommendation"] {
                excerpt(&mut option[field], limit);
            }
        }
        if projected.to_string().len() <= RESULT_BYTES || limit == 0 {
            return Some(projected);
        }
        limit /= 2;
    }
}

fn excerpt(value: &mut Value, limit: usize) {
    if let Some(text) = value.as_str()
        && text.len() > limit
    {
        *value = text[..text.floor_char_boundary(limit)].into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn options_capture_prioritizes_the_catalog_over_presentation_prose() {
        let alternatives = json!({
            "summary":"See the retained evidence.",
            "options":[
                {"id":"hold","title":"Hold for evidence",
                 "consequences":"Leaves the task paused. ".repeat(195),
                 "recommendation":"Recommended while evidence is missing."},
                {"id":"redirect","title":"Redirect the task","consequences":"Changes direction.",
                 "recommendation":"Only if the operator wants to change the scope."}
            ],
        });
        let response = json!({
            "status":"success", "command":"decision", "component_dir":"src",
            "result":{"message":"Duplicate report. ".repeat(500),
                "details":{"task_id":"decision","alternatives":alternatives}},
        });
        assert!(response.to_string().len() > RESULT_BYTES);
        let mut capture = CommandCapture::default();
        capture.record(&response, &[]);
        let result = capture.take_result();
        assert_eq!(result["result"]["details"]["alternatives"], alternatives);
        assert!(result["result"].get("message").is_none());
    }

    #[test]
    fn oversized_catalogs_keep_option_ids_and_redact_before_excerpting() {
        let options = (0..32)
            .map(|index| json!({
                "id": format!("option-{index}-{}", "x".repeat(110)),
                "title": format!("Choose alternative {index}"),
                "consequences": format!("prefix secret-cut-marker {}", "\u{2615}\"".repeat(1000)),
                "recommendation": "Consider the trade-offs. ".repeat(50),
            }))
            .collect::<Vec<_>>();
        let response = json!({
            "status":"success", "command":"decision", "component_dir":"src",
            "result":{"details":{"task_id":"decision","alternatives":{"summary":"Compare", "options":options}}},
        });
        let mut capture = CommandCapture::default();
        capture.record(&response, &["secret-cut-marker".into()]);
        let result = capture.take_result();
        assert!(result.to_string().len() <= RESULT_BYTES);
        let catalog = &result["result"]["details"]["alternatives"];
        assert_eq!(catalog["truncated"], true);
        let excerpted = catalog["options"].as_array().unwrap();
        assert_eq!(excerpted.len(), options.len());
        for (excerpt, full) in excerpted.iter().zip(options) {
            assert_eq!(excerpt["id"], full["id"]);
            let text = excerpt["consequences"].as_str().unwrap();
            assert!(!text.contains("secret"), "{text}");
            assert!(text.starts_with("prefix"));
            assert!(text.len() < full["consequences"].as_str().unwrap().len());
        }
    }
}
