use std::process::ExitStatus;

use serde_json::{Value, json};

use crate::krona::journal::{Disposition, RESULT_BYTES};

#[derive(Default)]
pub(super) struct CommandCapture {
    records: Vec<Value>,
    bytes: usize,
    omitted: bool,
    pub(super) outcome: Option<Disposition>,
    pub(super) operator_input: bool,
}

impl CommandCapture {
    pub(super) fn record_parser_response(&mut self, value: &Value, success: bool) {
        self.record(value);
        self.outcome = Some(if success {
            Disposition::Success
        } else {
            Disposition::Failure
        });
    }

    pub(super) fn record(&mut self, value: &Value) {
        if self.omitted {
            return;
        }
        let projection = decision_options(value);
        let size = projection.as_ref().unwrap_or(value).to_string().len();
        let framing = match self.records.len() {
            0 => 0,
            1 => 3, // opening and closing brackets and the first comma
            _ => 1,
        };
        self.bytes += framing + size;
        // Keep a single framed result for disposition and native approval
        // inspection; apply its retention bound only after that inspection.
        if !self.records.is_empty() && self.bytes > RESULT_BYTES {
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
            return json!({"omitted": "Command results exceed the handoff capture safeguard; inspect Bark"});
        }
        match self.records.len() {
            0 => json!({"omitted": "No structured command result was returned"}),
            1 => self.records.remove(0),
            _ => Value::Array(std::mem::take(&mut self.records)),
        }
    }
}

fn decision_options(value: &Value) -> Option<Value> {
    let details = &value["result"]["details"];
    let alternatives = &details["alternatives"];
    if value["status"] != "success"
        || value["command"] != "decision"
        || !alternatives["options"].is_array()
    {
        return None;
    }
    Some(json!({
        "status": "success",
        "command": "decision",
        "component_dir": value["component_dir"],
        "result": {"details": {
            "task_id": details["task_id"],
            "alternatives": alternatives,
        }},
    }))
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
                 "consequences":"Leaves the task paused. ".repeat(300),
                 "recommendation":"Recommended while evidence is missing."},
                {"id":"redirect","title":"Redirect the task","consequences":"Changes direction.",
                 "recommendation":"Only if the operator wants to change the scope. ".repeat(55)}
            ],
        });
        let response = json!({
            "status":"success", "command":"decision", "component_dir":"src",
            "result":{"message":"Duplicate report. ".repeat(500),
                "details":{"task_id":"decision","alternatives":alternatives}},
        });
        assert!(alternatives.to_string().len() > 8 * 1024);
        let mut capture = CommandCapture::default();
        capture.record(&response);
        let result = capture.take_result();
        assert_eq!(result["result"]["details"]["alternatives"], alternatives);
        assert!(result["result"].get("message").is_none());
    }

    #[test]
    fn multi_record_overflow_omits_the_body_without_changing_success() {
        let response = json!({"record":"x".repeat(RESULT_BYTES / 2)});
        let mut capture = CommandCapture::default();
        capture.record(&response);
        capture.record_parser_response(&response, true);
        assert!(capture.take_result()["omitted"].is_string());
        assert_eq!(capture.outcome, Some(Disposition::Success));
    }
}
