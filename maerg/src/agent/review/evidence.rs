use std::{collections::BTreeMap, path::PathBuf};

use serde::Deserialize;
use serde_json::{Value, json};

use crate::authoring::dependencies::{DependencySources, PUBLIC_API, PUBLIC_API_ROOT};

mod inspection;
mod project;
pub(crate) use inspection::Inspection;
pub(crate) use project::ArchitectSnapshot;

const INITIAL_BYTES: usize = 64 * 1024;
const EXCERPT_BYTES: usize = 2 * 1024;
const EXCERPT_LINES: usize = 40;
pub(crate) const ROUNDS: usize = 2;
pub(crate) const REQUESTS_PER_ROUND: usize = 3;

/// Evidence lookups available to an architect session. Unlike a review, an
/// architect is expected to read broadly, but the round budget is still
/// finite: an unbounded loop that re-requests the same excerpts burns the
/// whole wall budget without ever returning a final report. The cap is
/// generous enough for broad inspection; when it is exhausted the host
/// forces a final report from the evidence already supplied instead of
/// letting the session run to the wall clock.
pub(crate) const ARCHITECT_ROUNDS: usize = 12;
/// Requests per architect round; larger than a review round because the
/// architect may inspect several components in one pass.
pub(crate) const ARCHITECT_REQUESTS_PER_ROUND: usize = 8;

/// A phase-local snapshot; only its compact index and requested pages leave the host.
pub(crate) struct ReviewEvidence {
    initial: BTreeMap<&'static str, Vec<Value>>,
    files: BTreeMap<String, String>,
    omitted: bool,
    source_inspection: bool,
    public_api: Option<DependencySources>,
    /// Lazy, read-only project-wide snapshot for architect sessions.
    architect: Option<ArchitectSnapshot>,
    /// Root of the project the architect snapshot was taken from.
    architect_root: Option<PathBuf>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EvidenceRequest {
    // Fields are pub(crate) so the request loop can fingerprint a
    // request set for repetition detection without serializing it.
    pub(crate) path: String,
    pub(crate) start_line: Option<usize>,
    pub(crate) end_line: Option<usize>,
    pub(crate) query: Option<String>,
    pub(crate) operation: Option<Inspection>,
    pub(crate) start_byte: Option<usize>,
    pub(crate) cursor: Option<usize>,
    pub(crate) prefix: Option<String>,
}

impl ReviewEvidence {
    pub(crate) fn new(files: BTreeMap<String, String>) -> Self {
        Self {
            initial: BTreeMap::new(),
            files,
            omitted: false,
            source_inspection: false,
            public_api: None,
            architect: None,
            architect_root: None,
        }
    }

    /// Grants the architect read-only inspection of the whole project:
    /// every component's source, tests, intent documents, `TODOS.yaml`,
    /// architecture and root contract, plus the public API view when
    /// supplied. The snapshot is loaded lazily on first inspection and is
    /// never preloaded into the prompt.
    pub(crate) fn with_architect(mut self, project_dir: &std::path::Path) -> Self {
        self.architect_root = Some(project_dir.to_path_buf());
        self
    }

    pub(super) fn is_architect(&self) -> bool {
        self.architect_root.is_some()
    }

    /// Loads the project snapshot (if architect-enabled) and returns
    /// its compact index, so the architect starts from a map instead of
    /// guessing paths. The index is not subject to the initial-evidence
    /// cap: it is the architect's map, not metadata.
    pub(crate) fn architect_index_text(&mut self) -> Result<Option<String>, String> {
        if !self.is_architect() {
            return Ok(None);
        }
        Ok(Some(self.architect_snapshot()?.index_text()))
    }

    fn architect_snapshot(&mut self) -> Result<&ArchitectSnapshot, String> {
        if self.architect.is_none() {
            let Some(root) = self.architect_root.clone() else {
                return Err("architect inspection is not available in this phase".into());
            };
            self.architect = Some(project::load(&root)?);
        }
        Ok(self.architect.as_ref().expect("architect snapshot loaded"))
    }

    pub(crate) fn add(&mut self, field: &'static str, value: Value) {
        self.add_if_fits(field, value);
    }

    pub(crate) fn add_if_fits(&mut self, field: &'static str, value: Value) -> bool {
        self.initial.entry(field).or_default().push(value);
        if self.initial_text().len() > INITIAL_BYTES
            && let Some(entries) = self.initial.get_mut(field)
        {
            entries.pop();
            if entries.is_empty() {
                self.initial.remove(field);
            }
            self.omitted = true;
            return false;
        }
        true
    }

    pub(crate) fn files(&self) -> &BTreeMap<String, String> {
        &self.files
    }

    pub(crate) fn insert(&mut self, path: &str, body: String) {
        self.files.insert(path.to_owned(), body);
    }

    pub(crate) fn with_files(mut self, files: BTreeMap<String, String>) -> Self {
        self.files = files;
        self
    }

    pub(crate) fn with_source_inspection(mut self) -> Self {
        self.source_inspection = true;
        self
    }

    pub(super) fn has_source_inspection(&self) -> bool {
        self.source_inspection
    }

    pub(crate) fn with_public_api(mut self, sources: &DependencySources) -> Self {
        if sources.aliases().any(|alias| alias == PUBLIC_API) {
            self.public_api = Some(sources.clone());
        }
        self
    }

    pub(super) fn inspection_locations(&self) -> Option<String> {
        let mut locations = String::new();
        if self.is_architect() {
            locations.push_str(
                "You have read-only inspection of the whole project. List `.` for the project \
                 index (architecture, root contract, and every component's intent documents, \
                 TODOS.yaml, source and tests). Use project-relative paths such as \
                 `skott/CONTRACT.md`, `skott/TODOS.yaml`, or `maerg/src/agent.rs`. Peer and \
                 dependency source are in scope; nothing here is writable. ",
            );
        }
        if self.source_inspection {
            locations.push_str(
                "List `.` for the paged component source and test index. Use exact listed paths. \
                 Peer and dependency implementations are outside this review, except that a \
                 dependency component's CONTRACT.md (keyed `<component>/CONTRACT.md`) is \
                 supplied when the task depends on that component: judge the integration \
                 against that contract, not its implementation. ",
            );
        }
        if self.public_api.is_some() {
            locations.push_str(&format!(
                "List `{PUBLIC_API_ROOT}` with a crate prefix, then read `<crate>/index.html` \
                 or a specific Rustdoc page using byte paging. This view contains public \
                 workspace and dependency API HTML, never source pages."
            ));
        }
        (!locations.is_empty()).then_some(locations)
    }

    pub(super) fn initial_text(&self) -> String {
        json!({"evidence":self.initial,"budget_omissions":self.omitted}).to_string()
    }

    pub(super) fn advisory_text(&self, brief: Value) -> String {
        let artifacts: BTreeMap<_, _> = self
            .files
            .keys()
            .filter_map(|path| {
                let purpose = match path.as_str() {
                    "REQUIREMENTS.md" => "outcomes and verification obligations",
                    "CONTRACT.md" => "consumer-facing behavior and authority",
                    "DESIGN.md" => "internal design and constraints",
                    "ROOT_CONTRACT.md" => "global project constraints",
                    "PARENT_CONTRACT.md" => "immediate parent consumer contract",
                    "TASK_PROJECTION" => "canonical authored task definitions",
                    "TASK_GRAPH.json" => "ordered tasks, dependencies, and requirement references",
                    "PAUSED_TASK.json" => "selected task and retained pause reason",
                    "STALLED_TASK.json" => "selected phase definition (approved scope)",
                    "RETAINED_VERIFICATION_FAILURE.txt" => "historical verification diagnostic",
                    "PREVIOUS_HANDOFF.json" => {
                        "earlier advisory steps that did not advance the task"
                    }
                    "DISCUSSION.md" => "prior exchanges for this decision revision",
                    "SELECTED_OPTION.json" => "option explicitly selected by the operator",
                    "PROPOSED_DRAFT.json" => "proposed edits and paths to replacement documents",
                    "PROPOSED_RATIONALE.md" => "the draft's rationale, not operator instructions",
                    "candidate/REQUIREMENTS.md"
                    | "candidate/CONTRACT.md"
                    | "candidate/DESIGN.md" => {
                        "proposed replacement; compare with the current document"
                    }
                    "EVIDENCE_INDEX" => {
                        "paths to retained advisory reports, not compliance evidence"
                    }
                    _ if path.starts_with("tests/") => "task-declared public fixture or test",
                    _ => return None,
                };
                Some((path, purpose))
            })
            .collect();
        json!({"brief":brief,"artifact_map":artifacts}).to_string()
    }

    pub(crate) fn excerpt(&mut self, query: &EvidenceRequest, redactions: &[String]) -> Value {
        if let Some(operation) = query.operation {
            if self.is_architect() && !query.path.starts_with(PUBLIC_API_ROOT) {
                return match self.architect_snapshot() {
                    Ok(snapshot) => snapshot.inspect(operation, query, redactions),
                    Err(error) => {
                        json!({"path": super::redact(&query.path, redactions), "error": error})
                    }
                };
            }
            if let Some(sources) = &self.public_api
                && std::path::Path::new(&query.path).starts_with(PUBLIC_API_ROOT)
            {
                return inspection::public_api(sources, operation, query, redactions);
            }
            return if self.source_inspection {
                inspection::inspect(self, operation, query, redactions)
            } else {
                json!({"error":"source inspection is not available in this phase"})
            };
        }
        let EvidenceRequest {
            path,
            start_line,
            end_line,
            query,
            ..
        } = query;
        if path.len() > 256 || path.chars().any(char::is_control) {
            return json!({"error":"invalid evidence path; use an exact path from the map"});
        }
        let display_path = super::redact(path, redactions);
        let Some(file) = self.files.get(path) else {
            return json!({"path":display_path,"error":"not available in this review phase"});
        };
        let file = super::redact(file, redactions);
        let (start_line, end_line) = match (*start_line, *end_line, query.as_deref()) {
            (Some(start), Some(end), None)
                if start > 0 && end >= start && end - start < EXCERPT_LINES =>
            {
                (start, end)
            }
            (None, None, Some(query))
                if !query.trim().is_empty()
                    && query.len() <= 128
                    && !query.chars().any(char::is_control) =>
            {
                let Some(index) = file.lines().position(|line| line.contains(query)) else {
                    return json!({"path":display_path,"error":"literal not found in this path"});
                };
                (index.saturating_sub(2) + 1, index + 7)
            }
            _ => {
                return json!({
                    "path":display_path,
                    "error":"give one literal query or a one-based range of at most 40 lines"
                });
            }
        };
        let mut lines = Vec::new();
        let mut bytes = 0;
        let mut truncated = false;
        for line in file
            .lines()
            .skip(start_line - 1)
            .take(end_line - start_line + 1)
        {
            if line.len() > EXCERPT_BYTES {
                truncated = true;
                break;
            }
            let cost = json!(line).to_string().len() + 1;
            if bytes + cost > EXCERPT_BYTES {
                truncated = true;
                break;
            }
            bytes += cost;
            lines.push(line);
        }
        if lines.is_empty() {
            let error = if truncated {
                "first requested line exceeds the excerpt byte limit"
            } else {
                "range starts past end of file"
            };
            return json!({"path":display_path,"start_line":start_line,"error":error});
        }
        json!({
            "path":display_path,"start_line":start_line,"end_line":start_line + lines.len() - 1,
            "lines":lines,"byte_limited":truncated,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literal_lookup_returns_only_the_matching_area_and_caps_escaped_bytes() {
        let contents = format!(
            "unrelated\n{}\nneedle\n{}\n{}\ntail\n",
            "\n".repeat(12),
            "\\".repeat(800),
            "\u{03bb}".repeat(600)
        );
        let mut evidence =
            ReviewEvidence::new(BTreeMap::from([("src/fixture.rs".into(), contents)]));
        let query =
            serde_json::from_value(json!({"path":"src/fixture.rs","query":"needle"})).unwrap();
        let excerpt = evidence.excerpt(&query, &[]);
        assert_eq!(excerpt["byte_limited"], true);
        assert!(excerpt["lines"].to_string().len() <= EXCERPT_BYTES);
        assert!(
            excerpt["lines"]
                .as_array()
                .unwrap()
                .iter()
                .any(|entry| entry == "needle")
        );
        assert!(!excerpt.to_string().contains("unrelated"));
        assert!(!excerpt.to_string().contains("tail"));

        let query =
            serde_json::from_value(json!({"path":"src/fixture.rs","start_line":1,"end_line":41}))
                .unwrap();
        assert!(evidence.excerpt(&query, &[]).get("lines").is_none());
    }

    #[test]
    fn escaped_initial_evidence_budget_is_not_a_raw_string_length_limit() {
        let mut evidence = ReviewEvidence::new(BTreeMap::new());
        evidence.add("linked_clauses", json!("relevant"));
        evidence.add("linked_clauses", json!("\0".repeat(INITIAL_BYTES / 3)));
        let initial = evidence.initial_text();
        assert!(initial.len() <= INITIAL_BYTES);
        let initial: Value = serde_json::from_str(&initial).unwrap();
        assert_eq!(initial["evidence"]["linked_clauses"], json!(["relevant"]));
        assert_eq!(initial["budget_omissions"], true);
    }

    #[test]
    fn complete_named_contract_cases_can_exceed_the_old_eight_kib_limit() {
        let mut evidence = ReviewEvidence::new(BTreeMap::new());
        let case = json!({
            "case":"checks_integrated_behavior",
            "assertions": "assert_eq!(run_case(input), output);\n".repeat(300)
        });
        assert!(evidence.add_if_fits("named_contract_verification", case.clone()));
        let initial: Value = serde_json::from_str(&evidence.initial_text()).unwrap();
        assert_eq!(initial["evidence"]["named_contract_verification"][0], case);
        assert_eq!(initial["budget_omissions"], false);
    }
}
