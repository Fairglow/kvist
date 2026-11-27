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
        description: "When work is ready for Kvist to verify, call this tool alone. Cite files \
            you changed in this run and what each demonstrates. Reading files and identical \
            writes do not count. It cannot mark the task complete."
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
        let report: Self = serde_json::from_value(intent.arguments.clone()).map_err(|_| {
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
        for file in &report.evidence {
            if !bounded(&file.path, MAX_PATH)
                || file.path.chars().any(char::is_control)
                || !bounded(&file.observation, MAX_OBSERVATION)
                || !paths.insert(&file.path)
            {
                return Err("Each evidence entry needs a distinct bounded path and a nonempty bounded observation.".into());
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
