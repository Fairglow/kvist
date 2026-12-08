use std::collections::BTreeSet;

use sav::{ToolDefinition, ToolIntent};
use serde::{Deserialize, Serialize};
use serde_json::json;

const MAX_SUMMARY: usize = 4096;
const MAX_ENTRIES: usize = 16;
const MAX_PATH: usize = 512;
const MAX_OBSERVATION: usize = 1024;
pub(crate) const NAME: &str = "report_result";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct ResultReport {
    summary: String,
    evidence: Vec<FileEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FileEvidence {
    path: String,
    observation: String,
}

pub(super) fn definition() -> ToolDefinition {
    ToolDefinition {
        name: NAME.into(),
        description: "When the change is ready for Kvist to verify, call this tool alone. Cite \
            confirmed file changes from this run and what each demonstrates."
            .into(),
        parameters: json!({
            "type":"object","additionalProperties":false,"required":["summary","evidence"],
            "properties":{
                "summary":{"type":"string","minLength":1,"maxLength":MAX_SUMMARY},
                "evidence":{"type":"array","minItems":1,"maxItems":MAX_ENTRIES,"items":{
                    "type":"object","additionalProperties":false,"required":["path","observation"],
                    "properties":{
                        "path":{"type":"string","minLength":1,"maxLength":MAX_PATH,
                            "description":"Exact component-relative path changed by a confirmed authoring effect."},
                        "observation":{"type":"string","minLength":1,"maxLength":MAX_OBSERVATION}
                    }
                }}
            }
        }),
    }
}

impl ResultReport {
    pub(crate) fn parse(intent: &ToolIntent) -> Result<Self, String> {
        let mut report: Self = serde_json::from_value(intent.arguments.clone()).map_err(|_| {
            "Supply `summary` and an `evidence` array of objects with `path` and `observation`."
                .to_owned()
        })?;
        if !bounded(&report.summary, MAX_SUMMARY)
            || !(1..=MAX_ENTRIES).contains(&report.evidence.len())
        {
            return Err(
                "Supply a nonempty bounded summary and 1 to 16 file evidence entries.".into(),
            );
        }
        let mut paths = BTreeSet::new();
        for file in &mut report.evidence {
            if !bounded(&file.path, MAX_PATH)
                || file.path.chars().any(char::is_control)
                || !bounded(&file.observation, MAX_OBSERVATION)
            {
                return Err("Each evidence entry needs a distinct bounded path and a nonempty bounded observation.".into());
            }
            file.path = super::component_relative(&file.path)?.to_owned();
            if !paths.insert(&file.path) {
                return Err("Each evidence entry needs a distinct path.".into());
            }
        }
        Ok(report)
    }

    pub(crate) fn changed_markdown(&self, changed: &BTreeSet<String>) -> Result<String, String> {
        for file in &self.evidence {
            if !changed.contains(&file.path) {
                return Err(format!(
                    "Evidence path `{}` has no confirmed change in this run. Cite an approved file you changed; reads and identical writes do not count.",
                    file.path
                ));
            }
        }
        let mut answer = format!(
            "{}\n\n**Reported file evidence (advisory)**\n",
            self.summary.trim()
        );
        for file in &self.evidence {
            use std::fmt::Write as _;
            let _ = writeln!(
                answer,
                "- {}: {}",
                crate::presentation::literal(&file.path),
                crate::presentation::literal(file.observation.trim()),
            );
        }
        Ok(answer)
    }
}

fn bounded(text: &str, max_bytes: usize) -> bool {
    !text.trim().is_empty() && text.len() <= max_bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use sav::ToolIntent;

    fn intent(args: serde_json::Value) -> ToolIntent {
        ToolIntent {
            id: "report-call".to_owned(),
            provider_id: None,
            name: NAME.to_owned(),
            arguments: args,
        }
    }

    fn valid_args() -> serde_json::Value {
        serde_json::json!({
            "summary": "Made the change.",
            "evidence": [
                {"path": "src/lib.rs", "observation": "Added the helper."}
            ]
        })
    }

    #[test]
    fn valid_report_parses_and_renders_with_confirmed_change() {
        let report = ResultReport::parse(&intent(valid_args())).expect("valid report");
        let changed = BTreeSet::from(["src/lib.rs".to_owned()]);
        let markdown = report
            .changed_markdown(&changed)
            .expect("confirmed change present");
        assert!(markdown.contains("Made the change."));
        assert!(markdown.contains("src/lib.rs"));
        assert!(markdown.contains("Added the helper."));
    }

    #[test]
    fn report_without_confirmed_change_is_rejected() {
        let report = ResultReport::parse(&intent(valid_args())).expect("valid report");
        let changed = BTreeSet::new();
        let err = report
            .changed_markdown(&changed)
            .expect_err("no confirmed change");
        assert!(err.contains("src/lib.rs"));
        assert!(err.contains("no confirmed change"));
    }

    #[test]
    fn report_rejects_empty_summary_and_missing_evidence() {
        let no_summary = serde_json::json!({
            "summary": "",
            "evidence": [{"path": "src/lib.rs", "observation": "ok"}]
        });
        assert!(ResultReport::parse(&intent(no_summary)).is_err());

        let no_evidence = serde_json::json!({"summary": "ok", "evidence": []});
        assert!(ResultReport::parse(&intent(no_evidence)).is_err());
    }

    #[test]
    fn report_rejects_duplicate_evidence_paths() {
        let args = serde_json::json!({
            "summary": "ok",
            "evidence": [
                {"path": "src/lib.rs", "observation": "first"},
                {"path": "src/lib.rs", "observation": "duplicate"}
            ]
        });
        assert!(ResultReport::parse(&intent(args)).is_err());
    }

    #[test]
    fn report_rejects_oversized_summary_and_observation() {
        let big_summary = serde_json::json!({
            "summary": "x".repeat(MAX_SUMMARY + 1),
            "evidence": [{"path": "src/lib.rs", "observation": "ok"}]
        });
        assert!(ResultReport::parse(&intent(big_summary)).is_err());

        let big_observation = serde_json::json!({
            "summary": "ok",
            "evidence": [{"path": "src/lib.rs", "observation": "y".repeat(MAX_OBSERVATION + 1)}]
        });
        assert!(ResultReport::parse(&intent(big_observation)).is_err());
    }

    #[test]
    fn report_rejects_more_than_max_evidence_entries() {
        let entries: Vec<serde_json::Value> = (0..=MAX_ENTRIES)
            .map(|i| {
                serde_json::json!({
                    "path": format!("src/file{i}.rs"),
                    "observation": "ok"
                })
            })
            .collect();
        let args = serde_json::json!({"summary": "ok", "evidence": entries});
        assert!(ResultReport::parse(&intent(args)).is_err());
    }
}
