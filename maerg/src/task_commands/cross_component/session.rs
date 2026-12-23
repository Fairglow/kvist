//! The cross-component repair session: one bounded, tool-free model
//! call over frozen excerpts, validated against
//! `super::cross_component` policy, published only when the whole
//! workspace re-verifies green.
//!
//! The model never touches live files. It returns complete file
//! replacements as JSON; Kvist reads the current files, checks the
//! proposal (write roots, intent, manifest mechanics, test
//! anti-weakening, size and count bounds), re-reads each file and
//! publishes through the digest-pinned `replace_file_matching_digest`
//! only if the preimage still matches. If re-verification is red
//! after publication, the repair is reported as failed and the
//! operator recovers it — the session does not silently roll back
//! work it cannot prove was safe to revert.
//!
//! When the model says the fix needs intent, a public API, or a
//! dependency, or when a proposal would weaken a test, the session
//! returns an `Escalation` instead of editing. The caller stages a
//! plan on the owning component (`kvist task plan`) and reports the
//! scheduling hint; it never edits intent itself.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sav::{CancellationToken, ModelMessage, ModelRequest, ModelTransport, ToolChoice};
use serde::Deserialize;
use serde_json::{Value, json};

use super::{Escalation, MAX_REPAIR_FILE_BYTES, MAX_REPAIR_FILES, repair_roots, validate_proposal};
use crate::task_commands::{TaskContext, workspace_run_components};
use crate::{KvistError, Result};

const MAX_CONTEXT_BYTES: usize = 512 * 1024;
const MAX_RESPONSE_BYTES: usize = 512 * 1024;
const OUTPUT_TOKENS: u32 = 8192;
const DEADLINE_SECS: u64 = 300;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RepairResponse {
    /// `repair` when the model proposes file replacements; `escalate`
    /// when it believes the fix needs intent, an API, or a
    /// dependency change.
    action: String,
    #[serde(default)]
    edits: Vec<ProposedEdit>,
    #[serde(default)]
    escalation: Option<EscalationResponse>,
    explanation: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ProposedEdit {
    path: String,
    contents: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EscalationResponse {
    kind: String,
    detail: String,
}

/// One validated, digest-pinned edit ready to publish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RepairEdit {
    pub(crate) relative_path: PathBuf,
    pub(crate) original_digest: String,
    pub(crate) contents: String,
}

/// What one cross-component repair session did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RepairOutcome {
    /// Edits were validated and published; the caller must re-verify
    /// the whole workspace before reporting success.
    Published(Vec<RepairEdit>),
    /// The session stopped without editing; the failure needs a
    /// component task or a human.
    Escalated(Escalation),
    /// No model is available or the model could not produce a
    /// usable proposal. Nothing was changed.
    Unavailable(String),
}

/// Resolve the native model for the Developer role, or `None` when
/// no enabled native profile is configured. Cross-component repair
/// is opt-in by configuration: without a model it reports
/// `Unavailable` rather than failing the drain.
fn developer_native(project_dir: &Path) -> Result<Option<sav::registry::NativeModel>> {
    let config = crate::config::load(project_dir)?;
    let binding = config.agent.execution_role(crate::config::Role::Developer);
    let Some(resolved) = binding.resolved_profile.as_ref() else {
        return Ok(None);
    };
    if !resolved.profile.enabled {
        return Ok(None);
    }
    Ok(resolved.native().ok().cloned())
}

/// Read one file as bounded UTF-8, through the non-following
/// bounded reader so a link is never followed.
fn read_bounded(path: &Path, limit: usize) -> Result<String> {
    crate::file_io::read_text_bounded(path, limit).map_err(|source| KvistError::Io {
        operation: "read file for cross-component repair",
        path: path.to_path_buf(),
        source,
    })
}

fn digest_hex(bytes: &[u8]) -> String {
    use sha2::Digest;
    hex::encode(sha2::Sha256::digest(bytes))
}

/// Collect the frozen evidence for one failing stage: the stage
/// diagnostics, the intent of every runnable component (read-only),
/// and the source/test files the diagnostics locate.
fn gather_evidence(
    project_dir: &Path,
    contexts: &[TaskContext],
    detail: &str,
) -> Result<BTreeMap<String, String>> {
    let mut files: BTreeMap<String, String> = BTreeMap::new();
    let mut total = 0usize;
    let mut add = |key: String, text: String| {
        total = total.saturating_add(text.len());
        if total <= MAX_CONTEXT_BYTES {
            files.insert(key, text);
        }
    };
    // Intent is evidence, never edit material.
    for context in contexts {
        for name in ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md"] {
            let path = context.component_dir.join(name);
            if let Ok(text) = read_bounded(&path, 64 * 1024) {
                add(
                    context
                        .component_path
                        .join(name)
                        .to_string_lossy()
                        .into_owned(),
                    text,
                );
            }
        }
    }
    // Located source files from the diagnostic: `--> path:row:col`
    // and `panicked at path:row:col`.
    let mut seen = std::collections::BTreeSet::new();
    for line in detail.lines() {
        let Some(location) = line
            .trim_start()
            .strip_prefix("--> ")
            .or_else(|| line.trim_start().strip_prefix("panicked at "))
            .or_else(|| line.split(" panicked at ").nth(1))
        else {
            continue;
        };
        let Some((file, _)) = location
            .rsplit_once(':')
            .and_then(|(head, _)| head.rsplit_once(':').map(|(file, _)| (file, ())))
        else {
            continue;
        };
        let candidate = Path::new(file.trim());
        let relative = if candidate.is_absolute() {
            candidate
                .strip_prefix("/rust/project")
                .ok()
                .map(Path::to_path_buf)
        } else {
            Some(candidate.to_path_buf())
        };
        let Some(relative) = relative else { continue };
        if !relative.extension().is_some_and(|ext| ext == "rs") || !seen.insert(relative.clone()) {
            continue;
        }
        let path = project_dir.join(&relative);
        if let Ok(text) = read_bounded(&path, MAX_REPAIR_FILE_BYTES) {
            add(relative.to_string_lossy().into_owned(), text);
        }
    }
    Ok(files)
}

/// Normalize a model repair response into the canonical
/// `RepairResponse` shape. Models frequently return the escalation
/// fields flat — `{"action": "escalate", "kind": "...", "detail":
/// "..."}` — even when told the fields are nested; the strict
/// `deny_unknown_fields` parse then rejected a well-meant
/// escalation as invalid JSON. Move top-level `kind`/`detail` into
/// `escalation` when `escalation` is absent. Non-JSON input is
/// returned unchanged so the strict parse reports it.
fn normalize_repair_response(text: &str) -> String {
    let Ok(mut value) = serde_json::from_str::<Value>(text) else {
        return text.to_owned();
    };
    let Some(object) = value.as_object_mut() else {
        return text.to_owned();
    };
    if object.contains_key("escalation") {
        return text.to_owned();
    }
    let (Some(kind), Some(detail)) = (object.get("kind").cloned(), object.get("detail").cloned())
    else {
        return text.to_owned();
    };
    if object.get("action").and_then(Value::as_str) != Some("escalate") {
        return text.to_owned();
    }
    object.remove("kind");
    object.remove("detail");
    object.insert(
        "escalation".to_owned(),
        json!({ "kind": kind, "detail": detail }),
    );
    value.to_string()
}

fn repair_request(model: &str, brief: &Value) -> ModelRequest {
    ModelRequest {
        model: model.to_owned(),
        messages: vec![
            ModelMessage::System(
                "Repair a cross-component failure in a Rust workspace. You have write access \
                 to every component's src/ and tests/, every build.rs, and the external \
                 blackbox suites under tests/<member>/ — and read-only access to intent \
                 (REQUIREMENTS.md, CONTRACT.md, DESIGN.md, TODOS.yaml, ROOT_CONTRACT.md, \
                 kvist.toml). You may edit tests to fix harness wiring or stale code \
                 references, but you must never delete a test, add #[ignore], remove an \
                 assertion, or change an expected value: a test that encodes intent and \
                 is wrong is a decision, not a repair. Cargo.toml may change only target \
                 registrations ([[test]]/[[bench]]/[[example]] name, path, harness). If \
                 the fix requires changing intent, a public API, or a dependency, return \
                 action \"escalate\" with escalation: {\"kind\": \"intent\" | \"api\" | \"test\", \
                 \"detail\": \"...\"} naming the owning component — kind and detail live \
                 inside escalation, never at the top level. Otherwise return action \
                 \"repair\" with edits: complete replacement contents for each file \
                 (project-relative paths), and an explanation. The response must be \
                 exactly one of: {\"action\": \"repair\", \"edits\": [{\"path\": \"...\", \
                 \"contents\": \"...\"}], \"explanation\": \"...\"} or {\"action\": \
                 \"escalate\", \"escalation\": {\"kind\": \"...\", \"detail\": \"...\"}, \
                 \"explanation\": \"...\"}. Return only JSON. No tools or commands are \
                 available; the caller validates and publishes your proposal."
                    .to_owned(),
            ),
            ModelMessage::User(brief.to_string()),
        ],
        tools: Vec::new(),
        tool_choice: ToolChoice::None,
        reasoning_effort: None,
        output_schema: None,
        max_output_tokens: Some(OUTPUT_TOKENS),
    }
}

/// Run one cross-component repair session against a failing stage.
///
/// `stage` and `detail` come from the `verify` report. On success
/// the edits are published and the caller re-verifies; on
/// `Escalated`/`Unavailable` nothing was changed.
pub(crate) fn repair_stage(project_dir: &Path, stage: &str, detail: &str) -> Result<RepairOutcome> {
    let Some(native) = developer_native(project_dir)? else {
        return Ok(RepairOutcome::Unavailable(
            "no enabled native Developer model profile is configured; cross-component repair needs one".to_owned(),
        ));
    };
    let contexts = workspace_run_components(project_dir)?;
    if contexts.is_empty() {
        return Ok(RepairOutcome::Unavailable(
            "no runnable components were discovered".to_owned(),
        ));
    }
    let roots = repair_roots(project_dir, &contexts);
    let evidence = gather_evidence(project_dir, &contexts, detail)?;
    let brief = json!({
        "stage": stage,
        "diagnostic": detail,
        "evidence": evidence,
        "limits": {
            "max_files": MAX_REPAIR_FILES,
            "max_file_bytes": MAX_REPAIR_FILE_BYTES,
            "read_only": ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md", "TODOS.yaml", "ROOT_CONTRACT.md", "kvist.toml"],
        },
    });
    let deadline = Instant::now() + Duration::from_secs(DEADLINE_SECS);
    let remaining = deadline
        .checked_duration_since(Instant::now())
        .filter(|remaining| !remaining.is_zero())
        .ok_or_else(|| KvistError::AgentEvidenceFailed {
            reason: "cross-component repair exceeded its deadline".into(),
        })?;
    let transport = native
        .transport_bounded(remaining, MAX_RESPONSE_BYTES)
        .map_err(|error| KvistError::AgentEvidenceFailed {
            reason: format!("cross-component repair transport unavailable: {error}"),
        })?;
    let turn = transport
        .complete(
            &repair_request(&native.model, &brief),
            &CancellationToken::new(),
        )
        .map_err(|error| KvistError::AgentEvidenceFailed {
            reason: format!("cross-component repair model call failed: {error}"),
        })?;
    if !turn.tool_intents.is_empty() || turn.finish_reason != sav::FinishReason::Stop {
        return Ok(RepairOutcome::Unavailable(
            "model returned tools or incomplete output; no proposal was applied".to_owned(),
        ));
    }
    if turn.text.len() > MAX_RESPONSE_BYTES {
        return Ok(RepairOutcome::Unavailable(
            "model response exceeds the size bound; no proposal was applied".to_owned(),
        ));
    }
    // A malformed proposal is not a hard error: the caller still
    // owes the operator the stage report, and a retry with a
    // corrected prompt is cheaper than aborting the whole verify.
    // First normalize the flat escalation shape (`kind`/`detail` at
    // the top level) into the nested `escalation` object, then parse.
    let normalized = normalize_repair_response(&turn.text);
    let response: RepairResponse = match serde_json::from_str(&normalized) {
        Ok(response) => response,
        Err(error) => {
            return Ok(RepairOutcome::Unavailable(format!(
                "model returned invalid repair JSON ({error}); no proposal was applied"
            )));
        }
    };
    if response.action == "escalate" {
        let Some(escalation) = response.escalation else {
            return Ok(RepairOutcome::Unavailable(
                "model escalated without a reason".to_owned(),
            ));
        };
        return Ok(RepairOutcome::Escalated(match escalation.kind.as_str() {
            "intent" => Escalation::Intent(escalation.detail),
            "api" => Escalation::ApiOrDependency(escalation.detail),
            "test" => Escalation::WeakenedTest(escalation.detail),
            _ => Escalation::Unavailable(format!("unknown escalation kind `{}`", escalation.kind)),
        }));
    }
    if response.action != "repair" {
        return Ok(RepairOutcome::Unavailable(format!(
            "model returned unknown action `{}`",
            response.action
        )));
    }
    if response.edits.is_empty() {
        return Ok(RepairOutcome::Unavailable(
            "model proposed no edits; nothing was changed".to_owned(),
        ));
    }
    // Validate against the live files: read the current contents,
    // check the proposal, and only then publish digest-pinned.
    let mut edits: Vec<(PathBuf, String, String)> = Vec::new();
    for proposed in &response.edits {
        let relative = PathBuf::from(&proposed.path);
        if relative.is_absolute()
            || relative
                .components()
                .any(|component| matches!(component, std::path::Component::ParentDir))
        {
            return Ok(RepairOutcome::Unavailable(format!(
                "model proposed a non project-relative path `{}`; nothing was published",
                proposed.path
            )));
        }
        let Ok(before) = read_bounded(&project_dir.join(&relative), MAX_REPAIR_FILE_BYTES) else {
            return Ok(RepairOutcome::Unavailable(format!(
                "model proposed editing `{}` which is not a readable existing file; nothing was published",
                proposed.path
            )));
        };
        edits.push((relative, before, proposed.contents.clone()));
    }
    if let Err(reason) = validate_proposal(&roots, &edits) {
        // A weakening test edit is an escalation, not a hard error:
        // it means the fix belongs in a component task.
        if reason.contains("weakens a test") {
            return Ok(RepairOutcome::Escalated(Escalation::WeakenedTest(reason)));
        }
        if reason.contains("is intent") {
            return Ok(RepairOutcome::Escalated(Escalation::Intent(reason)));
        }
        return Ok(RepairOutcome::Unavailable(reason));
    }
    let mut published = Vec::new();
    for (relative, before, contents) in &edits {
        let destination = project_dir.join(relative);
        crate::file_io::replace_file_matching_digest(
            &destination,
            contents,
            &digest_hex(before.as_bytes()),
            MAX_REPAIR_FILE_BYTES as u64,
        )
        .map_err(|error| KvistError::AgentEvidenceFailed {
            reason: format!(
                "cross-component repair publication refused for `{}` (preimage changed): {error}",
                relative.display()
            ),
        })?;
        published.push(RepairEdit {
            relative_path: relative.clone(),
            original_digest: digest_hex(before.as_bytes()),
            contents: contents.clone(),
        });
    }
    Ok(RepairOutcome::Published(published))
}

/// Stage a component task for an escalation, when the owning
/// component can be determined from the detail. Returns the plan
/// id when a plan was staged, `None` when no model is available or
/// the owning component cannot be determined — the caller reports
/// the scheduling hint either way and never edits intent itself.
///
/// Staging uses the same model-backed planning path as
/// `kvist task plan --idea`, so the resulting plan is reviewed and
/// applied exactly like any other scheduled work.
pub(crate) fn stage_escalation(
    project_dir: &Path,
    escalation: &Escalation,
) -> Result<Option<String>> {
    let detail = match escalation {
        Escalation::Intent(detail)
        | Escalation::ApiOrDependency(detail)
        | Escalation::WeakenedTest(detail) => detail.clone(),
        Escalation::Unavailable(_) => return Ok(None),
    };
    // Find the owning component: the first runnable component whose
    // name appears in the detail.
    let contexts = workspace_run_components(project_dir)?;
    let owner = contexts.iter().find(|context| {
        context
            .component_path
            .file_name()
            .is_some_and(|name| detail.contains(name.to_string_lossy().as_ref()))
    });
    let Some(owner) = owner else {
        return Ok(None);
    };
    let idea = format!(
        "Cross-component repair escalated: {detail}. The workspace verification stage \
         that failed is recorded in the verify report. Resolve the intent, API, or \
         dependency change on this component, keeping its REQUIREMENTS.md, CONTRACT.md, \
         and DESIGN.md consistent, then re-verify the whole workspace."
    );
    let output = crate::task_commands::decisions::planning::stage(
        project_dir,
        &owner.component_path,
        Some(&idea),
        None,
        None,
    )?;
    Ok(output.plan_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn flat_escalation_shape_is_normalized_into_nested_escalation() {
        // The 2026-12-23 `kvist verify --cross-component` run failed
        // with `unknown field 'kind'` because the model returned the
        // escalation fields at the top level.
        let flat = r#"{"action": "escalate", "kind": "intent", "detail": "maerg requires an intent change", "explanation": "cannot repair"}"#;
        let response: RepairResponse =
            serde_json::from_str(&normalize_repair_response(flat)).expect("flat shape parses");
        assert_eq!(response.action, "escalate");
        let escalation = response.escalation.expect("escalation present");
        assert_eq!(escalation.kind, "intent");
        assert_eq!(escalation.detail, "maerg requires an intent change");
    }

    #[test]
    fn canonical_and_non_escalation_responses_are_unchanged() {
        let canonical = r#"{"action": "escalate", "escalation": {"kind": "api", "detail": "d"}, "explanation": "e"}"#;
        assert_eq!(normalize_repair_response(canonical), canonical);
        let repair = r#"{"action": "repair", "edits": [{"path": "maerg/src/lib.rs", "contents": "x"}], "explanation": "e"}"#;
        assert_eq!(normalize_repair_response(repair), repair);
        assert_eq!(normalize_repair_response("not json"), "not json");
        // A `kind` on a repair response is not an escalation.
        let repair_with_kind =
            r#"{"action": "repair", "kind": "intent", "edits": [], "explanation": "e"}"#;
        assert_eq!(
            normalize_repair_response(repair_with_kind),
            repair_with_kind
        );
    }
}
