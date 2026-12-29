//! Authoring tool-intent broker (ADR-0009).
//!
//! The model turn runs on the host and returns untrusted `ToolIntent` values. This
//! module is the broker: it authorizes each intent against a fixed, closed allowlist
//! with a deny-by-default, total policy, emitting only capability-bound
//! `CheckedIntent`s while recording every dropped intent as durable evidence.
//! Authorized effects are applied exclusively by the in-sandbox effect applier in
//! [`apply`], which re-validates each [`CheckedIntent`] and writes
//! without following symbolic links. A dropped intent is recorded, never executed:
//! it becomes no sandbox effect and no filesystem change.
//!
//! The security guarantee lives *here*, in this total policy function, not in the
//! sandbox. The sandbox (bubblewrap) is defense-in-depth: it is never the thing we
//! certify. The broker is the source of truth for which authoring actions exist. The
//! fixed [`ALLOWED_TOOLS`] / [`EffectOp`] vocabulary below is the set a model may
//! propose; anything outside it is dropped, so a change to the set of allowed agent
//! actions is a change to *this* code and its tests, never to an untrusted agent.
//! There is no external spec to sync with, and agents cannot extend the set
//! themselves. A single classifier handles every proposed action.
//!
//! ## Tool semantics
//!
//! - `write_file`: `destination` + `content`. Creates a new file or overwrites an
//!   existing regular file with the exact supplied bytes. The parent directory must
//!   already exist.
//! - `edit_file`: `destination` + `replace` + `content`. The target file must exist
//!   and `replace` must occur exactly once after preceding same-file edits; it is replaced
//!   with `content` (empty content deletes it). The identity of the resulting bytes
//!   is bound into the [`CheckedIntent`] so the applier can prove the result.
//! - `propose_decision`: validates a structured choice and alternatives before surfacing an
//!   impactful, uncovered decision for the user. It never writes a protected
//!   document; the maerg records a redacted proposal under the component state
//!   directory and ends the run in the awaiting-decision state.
//! - `request_dependency`: `name` + `origin`. Requests a new dependency. A request
//!   within policy (an exact, pinned revision) is recorded and accepted so the
//!   agent continues; a request outside policy (private, link-local, loopback,
//!   unverified, or unpinned origin) is surfaced as a decision and ends the run in
//!   the awaiting-decision state.

pub mod apply;
pub(crate) mod decision;
pub(crate) mod dependencies;
pub(crate) mod report;
mod search;

use std::{
    collections::BTreeMap,
    fs,
    path::{Component, Path, PathBuf},
};

use hex::encode as hex_encode;
use sav::{ModelTurn, ToolDefinition, ToolIntent};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

mod information;
use dependencies::DependencySources;
pub use information::InformationRequest;

/// The fixed, closed vocabulary of authoring tools the broker will ever authorize.
///
/// This is the authoritative enumeration of allowed agent authoring actions. It is
/// *not* supplied by agents: every model proposes arbitrary tool calls, and only
/// these names are ever authorized.
pub const ALLOWED_TOOLS: &[&str] = &[
    "read_file",
    "list_files",
    "search_files",
    "write_file",
    "edit_file",
    "propose_decision",
    "request_dependency",
    information::NAME,
    report::NAME,
];

/// Documents that must never be writable inside an authoring ancestor. These are
/// mounted read-only context; the broker refuses to authorize effects targeting them,
/// mirroring [`crate::sandbox`] intent-document handling.
pub const PROTECTED_DOCUMENTS: &[&str] = &[
    "REQUIREMENTS.md",
    "CONTRACT.md",
    "DESIGN.md",
    "TODOS.yaml",
    "IMPL.md",
];

/// Writable roots an authoring agent may modify, relative to the component directory.
/// Only these are ever granted read-write; everything else on the host stays
/// inaccessible as a guarantee of the broker, independent of the sandbox.
pub const WRITABLE_ROOTS: &[&str] = &["src", "tests"];

/// Maximum nesting depth (path components below the component root) of an authored
/// destination. Bounds how deep an agent may write.
pub const MAX_DESTINATION_DEPTH: usize = 24;

/// Maximum bytes of authored content permitted per effect. Sanity
/// bound only: a single authored file (for example a large generated
/// fixture) must still be writable.
pub const MAX_CONTENT_BYTES: usize = 1 << 21;

/// Maximum total authored-content bytes across a single plan.
pub const MAX_PLAN_CONTENT_BYTES: usize = 16 << 20;

/// Maximum bytes of a surfaced-decision summary or `why` justification. Bounds the
/// evidence recorded for a decision so a hostile model cannot bloat it.
pub const MAX_DECISION_BYTES: usize = 16 << 10;

/// Maximum bytes of a surfaced-decision patch or dependency origin. Bounds the
/// recorded proposal so a hostile model cannot bloat it.
pub const MAX_PATCH_BYTES: usize = 128 << 10;

/// Maximum length of a dependency crate identity. Bounds the recorded identity.
pub const MAX_DEPENDENCY_NAME_BYTES: usize = 64;

/// The class of an authorized authoring effect.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EffectOp {
    /// Create a new file, or overwrite an existing one with new content.
    Create,
    /// Modify an already-existing file.
    Modify,
}

/// A broker-authorized effect. This is the only thing the broker ever permits to be
/// applied; everything the model proposes is reduced to [`CheckedIntent`]s or dropped.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CheckedIntent {
    /// Turn-local call identity, echoed from the model intent.
    pub call_id: String,
    /// Authorized tool name (one of [`ALLOWED_TOOLS`]).
    pub tool: String,
    /// Whether the effect creates or modifies.
    pub op: EffectOp,
    /// Destination relative to the component directory. Never absolute, never
    /// contains `..`, never names a protected document, always under a writable root.
    pub destination: String,
    /// `sha256:hex` identity of the bytes the effect produces: the authored content
    /// for `write_file`, or the resulting file content for `edit_file`.
    pub content_identity: String,
    /// Host-only data used to stage an edit batch, never emitted as plan evidence.
    #[serde(skip)]
    pub(crate) edit: Option<CheckedEdit>,
    /// Bytes of the produced content for this effect, for plan-bound accounting.
    pub content_bytes: usize,
    /// Human-readable purpose bound to the grant.
    pub purpose: String,
    /// Execution tier selected by Kvist task policy, not by the model.
    pub execution_tier: crate::agn::ExecutionTier,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct CheckedEdit {
    starting_revision: String,
    content: String,
    sibling_calls: Vec<String>,
    work_bytes: usize,
}

impl CheckedIntent {
    pub(crate) fn calls(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.call_id.as_str()).chain(
            self.edit
                .iter()
                .flat_map(|edit| edit.sibling_calls.iter().map(String::as_str)),
        )
    }

    fn work_bytes(&self) -> usize {
        self.edit
            .as_ref()
            .map_or(self.content_bytes, |edit| edit.work_bytes)
    }

    pub(crate) fn edit_revision(&self) -> Option<&str> {
        self.edit
            .as_ref()
            .map(|edit| edit.starting_revision.as_str())
    }
}

/// A model intent the broker refused. Recorded, never executed: it becomes no sandbox
/// effect and no filesystem change.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DroppedIntent {
    /// Turn-local call identity of the refused intent.
    pub call_id: String,
    /// Model-selected tool name.
    pub tool: String,
    /// Non-secret, human-readable reason the intent was not authorized.
    pub reason: String,
}

/// A decision the agent surfaced for human intervention.
///
/// Recorded, never applied: it is persisted under the component state directory as
/// durable, inspectable evidence and ends the run in the awaiting-decision state.
/// It never contains bytes written to a protected intent document.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProposedDecision {
    /// Turn-local call identity, echoed from the model intent.
    pub call_id: String,
    /// Bounded, non-secret summary of the uncovered, impactful decision.
    pub summary: String,
    /// Why the issue is decision-worthy rather than a trivial, review-only matter.
    pub why: String,
    /// Optional proposed change, as a redacted patch or draft; never a protected
    /// document write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub patch: Option<String>,
}

/// A dependency the agent requested mid-task that is within the dependency
/// policy. Out-of-policy requests are surfaced as [`ProposedDecision`]s instead,
/// so a recorded request is by definition accepted for acquisition.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DependencyRequest {
    /// Turn-local call identity, echoed from the model intent.
    pub call_id: String,
    /// Crate or spec identity requested.
    pub name: String,
    /// Exact, declared origin (a pinned revision or a public VCS origin).
    pub origin: String,
    /// Non-secret policy justification recorded as evidence.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Semantics of a broker observation, independent of its human-readable content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReadOutcome {
    /// A successful file or directory inspection.
    Inspection,
    /// A failed inspection or a refused/unapplied proposal.
    Failed,
    /// An inspection exceeded its cooperative deadline.
    TimedOut,
    /// An authorized no-op or routine status note, not inspection progress.
    Advisory,
    /// A decision proposal needs correction before any same-turn effects.
    DecisionRevision,
    /// A standalone advisory information request needs a format correction.
    InformationRevision,
    /// A known read tool has malformed arguments; the batch needs correction.
    ArgumentRevision,
    /// A result report needs correction before verification.
    ResultRevision,
}

impl ReadOutcome {
    pub(crate) fn exit_code(self) -> i32 {
        i32::from(matches!(
            self,
            Self::Failed
                | Self::TimedOut
                | Self::DecisionRevision
                | Self::InformationRevision
                | Self::ArgumentRevision
                | Self::ResultRevision
        ))
    }
}

/// A bounded broker observation returned to the model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadRecord {
    /// Turn-local call identity, echoed from the model intent.
    pub call_id: String,
    /// Authorized inspection tool name.
    pub tool: String,
    /// Normalized component path or broker alias inspected.
    pub path: String,
    /// Bounded UTF-8 result returned to the model.
    pub content: String,
    /// Actual result semantics; errors never count as successful inspections.
    pub outcome: ReadOutcome,
}

/// The class of a brokered turn outcome. A single funnel routes every intent to
/// exactly one of these; the broker is total and infallible, so no untrusted
/// intent can panic, wedge, or silently vanish.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BrokerOutcome {
    /// A bounded, read-only inspection within the selected scope.
    Read(ReadRecord),
    /// An authorized write effect.
    Effect(CheckedIntent),
    /// A decision worthy of human intervention.
    Decision(ProposedDecision),
    /// A dependency request evaluated against policy.
    Request(DependencyRequest),
    /// A refused intent, with a non-secret reason.
    Drop(String),
}

/// The brokered result of authoring every intent from one model turn.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct AuthoringPlan {
    /// Bounded read-only inspections, in proposal order.
    #[serde(default)]
    pub reads: Vec<ReadRecord>,
    /// Authorized, capability-bound effects, in proposal order.
    pub effects: Vec<CheckedIntent>,
    /// Surfaced decisions, in proposal order, for durable evidence.
    pub decisions: Vec<ProposedDecision>,
    /// Accepted dependency requests, in proposal order, for acquisition.
    pub dependency_requests: Vec<DependencyRequest>,
    /// Exclusive advisory stop; no sibling calls were brokered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub information_request: Option<InformationRequest>,
    /// Attempt-bound result candidate. No sibling calls were brokered.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result_call: Option<String>,
    /// Refused intents, in proposal order, for the audit trail.
    pub dropped: Vec<DroppedIntent>,
}

impl AuthoringPlan {
    /// True when no effect was authorized.
    pub fn is_empty(&self) -> bool {
        self.effects.is_empty()
    }

    /// Number of refused intents.
    pub fn dropped_count(&self) -> usize {
        self.dropped.len()
    }

    /// True when any decision worthy of human intervention was surfaced.
    pub fn has_decision(&self) -> bool {
        !self.decisions.is_empty()
    }

    /// Number of surfaced decisions.
    pub fn decision_count(&self) -> usize {
        self.decisions.len()
    }

    /// Number of accepted dependency requests.
    pub fn dependency_request_count(&self) -> usize {
        self.dependency_requests.len()
    }

    /// Total byte charge across authorized effects and edit work.
    pub fn content_bytes(&self) -> usize {
        self.effects
            .iter()
            .map(CheckedIntent::work_bytes)
            .fold(0, usize::saturating_add)
    }

    /// Enforce the plan-wide content bound. Fails closed: when exceeded, every effect
    /// is dropped rather than applying a partial, over-budget plan.
    pub fn enforce_bound(&mut self, policy: &BrokerPolicy) {
        if self.content_bytes() > policy.max_plan_content_bytes {
            for effect in self.effects.drain(..) {
                for id in effect.calls() {
                    self.dropped.push(DroppedIntent {
                        call_id: id.to_owned(),
                        tool: effect.tool.clone(),
                        reason: format!(
                            "authorized plan content exceeds the {}-byte plan bound",
                            policy.max_plan_content_bytes
                        ),
                    });
                }
            }
        }
    }
}

/// The broker authorization policy. Constructed once from project constraints and
/// reused across turns; it carries only bounds and the writable-root set.
#[derive(Debug, Clone)]
pub struct BrokerPolicy {
    /// Writable roots relative to the component directory.
    pub writable_roots: Vec<String>,
    /// Per-effect content byte bound.
    pub max_content_bytes: usize,
    /// Per-effect destination depth bound.
    pub max_destination_depth: usize,
    /// Plan-wide authored-content byte bound.
    pub max_plan_content_bytes: usize,
    /// Map the virtual `tests/` root to one flat public-contract suite.
    pub flat_contract_suite: bool,
}

impl Default for BrokerPolicy {
    fn default() -> Self {
        Self {
            writable_roots: WRITABLE_ROOTS.iter().map(|&root| root.to_owned()).collect(),
            max_content_bytes: MAX_CONTENT_BYTES,
            max_destination_depth: MAX_DESTINATION_DEPTH,
            max_plan_content_bytes: MAX_PLAN_CONTENT_BYTES,
            flat_contract_suite: false,
        }
    }
}

impl BrokerPolicy {
    pub(crate) fn contract_suite() -> Self {
        Self {
            writable_roots: vec!["tests".to_owned()],
            flat_contract_suite: true,
            ..Self::default()
        }
    }
}

/// One authorized effect staged for in-sandbox application. The host writes it
/// under the component state directory; the effect applier reads it back through a
/// read-only mount, re-validates every bound, proves the content identity, and
/// applies the effect without following symbolic links. Staging and application
/// share this exact shape so nothing the model proposed can change in transit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StagedIntent {
    /// Staged-intent schema version.
    pub schema_version: u32,
    /// Turn-local call identity, echoed from the model intent.
    pub call_id: String,
    /// Authorized tool name (one of [`ALLOWED_TOOLS`]).
    pub tool: String,
    /// Destination relative to the component directory.
    pub destination: String,
    /// `sha256:hex` identity the applier must prove before writing.
    pub content_identity: String,
    /// Full UTF-8 image authorized by the broker.
    pub content: String,
    /// Required starting revision for an edit; not present for a full write.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub starting_revision: Option<String>,
}

/// Schema version of [`StagedIntent`].
pub const STAGED_INTENT_SCHEMA_VERSION: u32 = 2;

/// Authorize every untrusted intent returned by one model turn.
///
/// `component_root` anchors the writable roots; destinations are normalized relative
/// to it. Total and infallible: no intent can panic, and a malformed, suspect, or
/// disallowed intent is recorded in `dropped` rather than propagated, so a hostile or
/// buggy model can neither wedge the broker nor escape through an error.
pub fn authorize_turn(
    component_root: &Path,
    turn: &ModelTurn,
    policy: &BrokerPolicy,
) -> AuthoringPlan {
    authorize_turn_with_context(
        component_root,
        turn,
        policy,
        &Default::default(),
        &DependencySources::default(),
    )
}

pub(crate) fn authorize_turn_with_context(
    component_root: &Path,
    turn: &ModelTurn,
    policy: &BrokerPolicy,
    documents: &BTreeMap<&str, String>,
    dependencies: &DependencySources,
) -> AuthoringPlan {
    let dependencies = dependencies.for_scope(policy.flat_contract_suite);
    let mut plan = authorize_with_context(
        component_root,
        &turn.tool_intents,
        policy,
        documents,
        &dependencies,
    );

    let mut retained_drops = Vec::new();
    for dropped in plan.dropped.drain(..) {
        if matches!(dropped.tool.as_str(), "edit_file" | "write_file") {
            let scope_error = dropped.reason.contains("names a protected intent document")
                || dropped.reason.contains("is not under a writable root");
            let (path, guidance) = if scope_error {
                (
                    "write-scope-error",
                    "Protected intent documents are read-only. Use an approved source or test destination.",
                )
            } else {
                (
                    "edit-error",
                    "Reread the target with `read_file`. For a batch, submit the corrected edits in order; no edit in the rejected batch was written.",
                )
            };
            plan.reads.push(ReadRecord {
                outcome: ReadOutcome::Failed,
                call_id: dropped.call_id,
                tool: dropped.tool,
                path: path.to_owned(),
                content: format!("error: {} (not applied). {guidance}", dropped.reason),
            });
        } else {
            retained_drops.push(dropped);
        }
    }
    plan.dropped = retained_drops;
    plan
}

/// Authorize a bare slice of untrusted intents (used by the host turn and tests).
pub fn authorize_intents(
    component_root: &Path,
    intents: &[ToolIntent],
    policy: &BrokerPolicy,
) -> AuthoringPlan {
    authorize_with_context(
        component_root,
        intents,
        policy,
        &Default::default(),
        &DependencySources::default(),
    )
}

pub(crate) fn check_required_read(
    component_root: &Path,
    path: &str,
    policy: &BrokerPolicy,
    documents: &BTreeMap<&str, String>,
    dependencies: &DependencySources,
) -> Result<(), String> {
    let dependencies = dependencies.for_scope(policy.flat_contract_suite);
    let intent = ToolIntent {
        id: "required-input".into(),
        provider_id: None,
        name: "read_file".into(),
        arguments: serde_json::json!({"path": path, "start_line": 1, "end_line": 1}),
    };
    match classify_intent(
        component_root,
        &intent,
        policy,
        documents,
        &dependencies,
        &mut search::Budget::default(),
    ) {
        BrokerOutcome::Read(read) if read.outcome == ReadOutcome::Inspection => Ok(()),
        BrokerOutcome::Read(read) => Err(read.content),
        BrokerOutcome::Drop(reason) => Err(reason),
        _ => Err("unexpected outcome from the read broker".into()),
    }
}

fn authorize_with_context(
    component_root: &Path,
    intents: &[ToolIntent],
    policy: &BrokerPolicy,
    documents: &BTreeMap<&str, String>,
    dependencies: &DependencySources,
) -> AuthoringPlan {
    if let Some(intent) = intents
        .iter()
        .find(|intent| intent.name == information::NAME)
    {
        return match intents {
            [_] => match InformationRequest::parse(intent) {
                Ok(request) => AuthoringPlan {
                    information_request: Some(request),
                    ..AuthoringPlan::default()
                },
                Err(reason) => AuthoringPlan {
                    reads: vec![ReadRecord {
                        outcome: ReadOutcome::InformationRevision,
                        call_id: intent.id.clone(),
                        tool: intent.name.clone(),
                        path: "information-revision".into(),
                        content: reason,
                    }],
                    ..AuthoringPlan::default()
                },
            },
            _ => information_drops(
                intents,
                "Call `request_information` alone; no calls in this batch were executed.",
            ),
        };
    }
    if let Some(intent) = intents.iter().find(|intent| intent.name == report::NAME) {
        return AuthoringPlan {
            result_call: Some(intent.id.clone()),
            ..AuthoringPlan::default()
        };
    }

    let destinations = intents
        .iter()
        .map(|intent| {
            if !matches!(intent.name.as_str(), "edit_file" | "write_file") {
                return None;
            }
            let destination = intent.arguments.get("destination")?.as_str()?;
            normalize_destination(component_root, destination, policy)
                .ok()
                .filter(|path| {
                    policy.flat_contract_suite || path != &component_root.join("Cargo.toml")
                })
        })
        .collect::<Vec<_>>();
    let mut groups = BTreeMap::<&Path, Vec<usize>>::new();
    for (index, destination) in destinations.iter().enumerate() {
        if let Some(path) = destination {
            groups.entry(path).or_default().push(index);
        }
    }
    groups.retain(|_, indices| indices.iter().any(|&i| intents[i].name == "edit_file"));

    let mut plan = AuthoringPlan::default();
    let mut search_budget = search::Budget::default();
    for (index, intent) in intents.iter().enumerate() {
        if let Some(path) = destinations[index].as_deref()
            && let Some(indices) = groups.get(path)
        {
            if indices.first() == Some(&index) {
                let calls = indices.iter().map(|&i| &intents[i]).collect::<Vec<_>>();
                match authorize_edit_batch(component_root, path, &calls, policy) {
                    Ok(effect) => plan.effects.push(effect),
                    Err(reason) => {
                        plan.dropped
                            .extend(calls.into_iter().map(|call| DroppedIntent {
                                call_id: call.id.clone(),
                                tool: call.name.clone(),
                                reason: reason.clone(),
                            }))
                    }
                }
            }
            continue;
        }
        match classify_intent(
            component_root,
            intent,
            policy,
            documents,
            dependencies,
            &mut search_budget,
        ) {
            BrokerOutcome::Read(read) => plan.reads.push(read),
            BrokerOutcome::Effect(checked) => plan.effects.push(checked),
            BrokerOutcome::Decision(decision) => plan.decisions.push(decision),
            BrokerOutcome::Request(request) => plan.dependency_requests.push(request),
            BrokerOutcome::Drop(reason) => plan.dropped.push(DroppedIntent {
                call_id: intent.id.clone(),
                tool: intent.name.clone(),
                reason,
            }),
        }
    }
    // The plan-wide bound is enforced here so no caller can observe an
    // over-budget plan, applied or otherwise.
    plan.enforce_bound(policy);
    plan
}

fn information_drops(intents: &[ToolIntent], reason: &str) -> AuthoringPlan {
    AuthoringPlan {
        dropped: intents
            .iter()
            .map(|intent| DroppedIntent {
                tool: intent.name.clone(),
                call_id: intent.id.clone(),
                reason: reason.into(),
            })
            .collect(),
        ..AuthoringPlan::default()
    }
}

/// Reduce a single untrusted intent to a brokered outcome or a drop reason.
///
/// Deny-by-default: the tool name must be in [`ALLOWED_TOOLS`]; arguments must be a
/// JSON object. Write tools additionally require a normalized destination and
/// bounded content; the decision tool validates a structured arbitration
/// request; the dependency tool validates its identity and origin against the
/// dependency policy. Failure is a drop reason or a failed tool observation.
fn classify_intent(
    component_root: &Path,
    intent: &ToolIntent,
    policy: &BrokerPolicy,
    documents: &BTreeMap<&str, String>,
    dependencies: &DependencySources,
    search_budget: &mut search::Budget,
) -> BrokerOutcome {
    if intent.name.trim().is_empty() {
        return BrokerOutcome::Drop("tool name is empty".to_owned());
    }
    if !ALLOWED_TOOLS.contains(&intent.name.as_str()) {
        return BrokerOutcome::Drop(format!(
            "tool `{}` is not in the authorized authoring set {:?}",
            intent.name, ALLOWED_TOOLS
        ));
    }
    if intent.name == "propose_decision" {
        if intent.arguments.get("_malformed_arguments_error").is_some() {
            return BrokerOutcome::Read(decision::revision(
                intent,
                "arguments were malformed or truncated; resend a complete JSON object",
            ));
        }
        return match decision::validate(intent) {
            Ok(proposal) => BrokerOutcome::Decision(proposal),
            Err(reason) => BrokerOutcome::Read(decision::revision(intent, &reason)),
        };
    }
    let read_tool = matches!(
        intent.name.as_str(),
        "read_file" | "list_files" | "search_files"
    );
    if read_tool && let Some(reason) = read_argument_error(intent, documents, dependencies) {
        let guidance = if intent.name == "read_file" {
            r#"Use a path returned by `list_files` or an exact context alias, e.g. {"path":"CONTRACT.md","search":"Verification"}."#
        } else if intent.name == "search_files" {
            r#"Use a narrow component-relative path and one literal, e.g. {"path":"src","query":"verification_pause"} (no newline or regex)."#
        } else {
            r#"Use a component-relative directory, e.g. {"path":"src"}, or {} to list the component root."#
        };
        return BrokerOutcome::Read(ReadRecord {
            outcome: ReadOutcome::ArgumentRevision,
            call_id: intent.id.clone(),
            tool: intent.name.clone(),
            path: "invalid-read-arguments".into(),
            content: format!("not executed: {reason}. {guidance}"),
        });
    }
    let Some(obj) = intent.arguments.as_object() else {
        return BrokerOutcome::Drop(format!(
            "tool `{}` arguments must be a JSON object",
            intent.name
        ));
    };
    if let Some(err) = obj
        .get("_malformed_arguments_error")
        .and_then(serde_json::Value::as_str)
    {
        let preview = obj
            .get("_malformed_arguments_preview")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        return BrokerOutcome::Read(ReadRecord {
            outcome: ReadOutcome::Failed,
            call_id: intent.id.clone(),
            tool: intent.name.clone(),
            path: "malformed-tool-arguments".to_owned(),
            content: format!(
                "warning: tool call to `{}` had malformed or truncated JSON arguments ({err}; preview: `{preview}`) and was not applied. If you still need to call `{}`, resend it with valid, smaller JSON arguments; if your task changes are already complete, submit `report_result` with confirmed file evidence.",
                intent.name, intent.name
            ),
        });
    }
    warn_extra_tool_arguments(&intent.name, obj);
    if read_tool
        && let Some(path) = obj
            .get("path")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
        && dependencies.contains(path)
    {
        return dependencies
            .inspect(intent, obj, path, search_budget)
            .map_or_else(BrokerOutcome::Drop, BrokerOutcome::Read);
    }
    match intent.name.as_str() {
        "read_file" => match authorize_read_file(
            component_root,
            intent,
            obj,
            documents,
            policy.flat_contract_suite,
        ) {
            Ok(read) => BrokerOutcome::Read(read),
            Err(reason) => BrokerOutcome::Drop(format!(
                "{reason}. Use a file listed by `list_files` or read an exact context alias, \
                 e.g. {{\"path\":\"CONTRACT.md\"}}. For a peer API use its supplied public \
                 contract, or request that contract if it is not in the brief."
            )),
        },
        "list_files" => {
            match authorize_list_files(component_root, intent, obj, policy.flat_contract_suite) {
                Ok(read) => BrokerOutcome::Read(read),
                Err(reason) => BrokerOutcome::Drop(reason),
            }
        }
        "search_files" => match search::authorize(
            component_root,
            intent,
            obj,
            search_budget,
            policy.flat_contract_suite,
        ) {
            Ok(read) => BrokerOutcome::Read(read),
            Err(reason) => BrokerOutcome::Drop(reason),
        },
        "write_file" => {
            if !policy.flat_contract_suite
                && let Some(outcome) = check_manifest_decision(component_root, intent, obj)
            {
                return outcome;
            }
            if let Some(noop_or_guard) = check_write_noop_or_destructive_overwrite(
                component_root,
                intent,
                obj,
                policy.flat_contract_suite,
            ) {
                return noop_or_guard;
            }
            match authorize_write(component_root, intent, obj, policy) {
                Ok(effect) => BrokerOutcome::Effect(effect),
                Err(reason) => BrokerOutcome::Drop(reason),
            }
        }
        "edit_file" => {
            if !policy.flat_contract_suite
                && let Some(outcome) = check_manifest_decision(component_root, intent, obj)
            {
                return outcome;
            }
            let result = string_arg(obj, "destination", false)
                .and_then(|path| normalize_destination(component_root, &path, policy))
                .and_then(|path| authorize_edit_batch(component_root, &path, &[intent], policy));
            result.map_or_else(BrokerOutcome::Drop, BrokerOutcome::Effect)
        }
        "request_dependency" if policy.writable_roots.iter().any(|root| root == "src") => {
            classify_dependency(intent, obj)
        }
        "request_dependency" => BrokerOutcome::Drop(
            "dependency requests are not authorized for a tests-only scope".into(),
        ),
        // The allowlist check above makes this arm unreachable; it is kept as a
        // fail-closed default rather than a panic.
        _ => BrokerOutcome::Drop(format!(
            "tool `{}` is not in the authorized authoring set {:?}",
            intent.name, ALLOWED_TOOLS
        )),
    }
}

fn read_argument_error(
    intent: &ToolIntent,
    documents: &BTreeMap<&str, String>,
    dependencies: &DependencySources,
) -> Option<String> {
    let Some(obj) = intent.arguments.as_object() else {
        return Some("arguments must be a JSON object".into());
    };
    if obj.contains_key("_malformed_arguments_error") {
        return Some("arguments were malformed or truncated JSON".into());
    }
    if matches!(intent.name.as_str(), "read_file" | "search_files") || obj.contains_key("path") {
        match obj.get("path") {
            Some(value) if value.as_str().is_some_and(|path| !path.trim().is_empty()) => {
                let path = value.as_str()?.trim();
                if Path::new(path).is_absolute()
                    && component_relative(path).is_err()
                    && !Path::new(path)
                        .components()
                        .any(|part| part == Component::ParentDir)
                    && !(intent.name == "read_file" && documents.contains_key(path))
                    && !dependencies.contains(path)
                {
                    return Some(
                        "absolute path is not a broker-readable location for this tool".into(),
                    );
                }
            }
            Some(_) => return Some("argument `path` must be a non-empty string".into()),
            None => return Some("missing required argument `path`".into()),
        }
        if intent.name == "search_files" {
            return search::argument_error(obj);
        }
    }
    if intent.name == "list_files"
        && let Some(prefix) = obj.get("prefix")
        && !prefix.as_str().is_some_and(|prefix| {
            !prefix.is_empty()
                && prefix.len() <= 256
                && !prefix.contains('/')
                && !prefix.chars().any(char::is_control)
                && obj
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|path| dependencies.contains(path.trim()))
        })
    {
        return Some("`prefix` must be a nonempty filename prefix on a dependency listing".into());
    }
    if intent.name == "read_file" {
        if let Some(limit) = obj.get("max_bytes")
            && (!limit
                .as_u64()
                .is_some_and(|limit| (4..=dependencies::MAX_SOURCE_PAGE_BYTES).contains(&limit))
                || !obj.contains_key("start_byte"))
        {
            return Some("`max_bytes` must be between 4 and 4096 and requires `start_byte`".into());
        }
        if let Some(offset) = obj.get("start_byte")
            && (offset.as_u64().is_none()
                || ["start_line", "end_line", "search"]
                    .iter()
                    .any(|key| obj.contains_key(*key))
                || !obj
                    .get("path")
                    .and_then(serde_json::Value::as_str)
                    .is_some_and(|path| dependencies.contains(path.trim())))
        {
            return Some(
                "use `start_byte` with a dependency path and no line range or search".into(),
            );
        }
        for key in ["start_line", "end_line"] {
            if obj.get(key).is_some_and(|value| {
                !value
                    .as_u64()
                    .is_some_and(|line| line > 0 && usize::try_from(line).is_ok())
            }) {
                return Some(format!("argument `{key}` must be a positive line number"));
            }
        }
        if obj.get("search").is_some_and(|value| !value.is_string()) {
            return Some("argument `search` must be a string".into());
        }
    }
    None
}

/// The set of host substrings that mark an origin private, link-local, loopback,
/// or otherwise unverified-remote and therefore outside the dependency policy.
const UNVERIFIED_ORIGIN_PREFIXES: [&str; 6] = [
    "127.",
    "10.",
    "192.168.",
    "169.254.",
    "localhost",
    "file://",
];

/// Rejects an RFC 1918 `172.16.0.0/12` private address by its first two octets,
/// so the whole `172.16.0.0`–`172.31.255.255` block is refused, not just the
/// `172.16.` and `172.17.` prefixes. Handles both bare IP origins and VCS
/// origins with a scheme prefix (e.g. `git+https://172.20.0.5/crate.git`).
/// A non-numeric or malformed address is not a private IP and is left for the
/// scheme and pinning checks.
fn is_rfc1918_private_ip(origin: &str) -> bool {
    // Strip the scheme prefix (e.g. "git+https://", "https://") if present,
    // then take the host (IP) part before any port or path.
    let host = origin.split("://").last().unwrap_or(origin);
    let ip = host.split(['/', ':']).next().unwrap_or("");
    let Some((first, rest)) = ip.split_once('.') else {
        return false;
    };
    first == "172"
        && rest
            .split_once('.')
            .and_then(|(second, _)| second.parse::<u8>().ok())
            .is_some_and(|second| (16..=31).contains(&second))
}

/// Rejects an origin that is private, link-local, loopback, a local path, or a
/// VCS/registry scheme pointing at a non-public host. Public crates.io and public
/// VCS hosts are not rejected here; the caller additionally requires an exact,
/// pinned revision.
fn is_unverified_origin(origin: &str) -> bool {
    UNVERIFIED_ORIGIN_PREFIXES
        .iter()
        .any(|prefix| origin.starts_with(prefix))
    || is_rfc1918_private_ip(origin)
    || origin.starts_with("./")
    || origin.starts_with("/")
    // Any scheme other than a public http(s) or git-over-http(s)/ssh VCS origin
    // (path, ftp, custom, git+http) is treated as unverified here.
    || origin.contains("://")
        && !origin.starts_with("https://")
        && !origin.starts_with("git+https://")
        && !origin.starts_with("git+ssh://")
        && !origin.starts_with("ssh://")
}

/// Whether a crate identity looks like a plausible registry name (letters,
/// digits, `-`, `_`, `.`), used to reject malformed dependency names.
fn looks_like_crate_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_DEPENDENCY_NAME_BYTES
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.'))
}

/// Whether the leading character of an unpinned-precedence operator marks the
/// origin as a range/comparator/wildcard rather than an exact revision.
fn has_version_precedence_operator(origin: &str) -> bool {
    matches!(
        origin.bytes().next(),
        Some(b'^' | b'~' | b'>' | b'<' | b'=')
    )
}

/// Whether an origin is an exact, three-part semver revision with an optional
/// pre-release/build suffix. Wildcards (`1.x`, `*`), ranges, comparators, and
/// partials (`1`, `1.2`) are rejected.
fn is_exact_semver(value: &str) -> bool {
    if value
        .bytes()
        .any(|byte| matches!(byte, b'*' | b'>' | b'<' | b'=' | b'^' | b'~'))
    {
        return false;
    }
    let mut numbers = value.split('.');
    let core = matches!(
        (numbers.next(), numbers.next(), numbers.next()),
        (
            Some(major),
            Some(minor),
            Some(patch)
        ) if !major.is_empty()
            && !minor.is_empty()
            && !patch.is_empty()
            && numbers.next().is_none()
            && major.bytes().all(|byte| byte.is_ascii_digit())
            && minor.bytes().all(|byte| byte.is_ascii_digit())
            && patch.bytes().all(|byte| byte.is_ascii_digit())
    );
    if !core {
        return false;
    }
    // The pre-release/build suffix, if present after `-` or `+`, may contain
    // dotted alphanumeric identifiers; an empty identifier is rejected.
    for tail in value.split(['-', '+']).skip(1) {
        if tail.is_empty()
            || !tail
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
        {
            return false;
        }
    }
    true
}

/// Whether a VCS `?rev=`/`?tag=` fragment pins the origin to a specific, non-empty
/// reference (a long commit-ish or a tag), rather than an empty or wildcard ref.
fn vcs_ref_is_pinned(value: &str) -> bool {
    let value = value.split('&').next().unwrap_or("").trim();
    !value.is_empty()
        && value.len() >= 7
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.'))
}

/// Whether an origin is an exact, pinned revision rather than a wildcard, range,
/// comparator, branch, or unpinned partial. Crates.io revisions are `x.y.z` with
/// an optional pre-release/build suffix; public VCS origins require an explicit
/// `?rev=` or `?tag=` fragment.
fn looks_pinned(origin: &str) -> bool {
    if has_version_precedence_operator(origin) {
        return false;
    }
    if is_exact_semver(origin) {
        return true;
    }
    let Some((scheme, rest)) = origin.split_once("://") else {
        return false;
    };
    if !matches!(scheme, "https" | "git+https" | "git+ssh" | "ssh") {
        return false;
    }
    match rest.split_once("?rev=") {
        Some((_, rev)) => vcs_ref_is_pinned(rev),
        None => match rest.split_once("?tag=") {
            Some((_, tag)) => vcs_ref_is_pinned(tag),
            None => false,
        },
    }
}

/// Evaluates a dependency request against policy. Returns the recorded request
/// when the origin is an exact, pinned, non-private revision, with a policy
/// justification; returns a surfaced decision otherwise.
fn classify_dependency(
    intent: &ToolIntent,
    obj: &serde_json::Map<String, serde_json::Value>,
) -> BrokerOutcome {
    let name = match obj.get("name").and_then(serde_json::Value::as_str) {
        None | Some("") => {
            return BrokerOutcome::Drop("argument `name` must be non-empty".to_owned());
        }
        Some(name) if !looks_like_crate_name(name) => {
            return BrokerOutcome::Drop(format!(
                "dependency `{name}` is not a plausible crate identity"
            ));
        }
        Some(name) => name.to_owned(),
    };
    let origin = match obj.get("origin").and_then(serde_json::Value::as_str) {
        None | Some("") => {
            return BrokerOutcome::Drop("argument `origin` must be non-empty".to_owned());
        }
        Some(origin) => origin,
    };
    if is_unverified_origin(origin) {
        return BrokerOutcome::Decision(ProposedDecision {
            call_id: intent.id.clone(),
            summary: format!(
                "dependency `{name}` origin `{origin}` is private, link-local, loopback, a local path, or an unverified remote"
            ),
            why: "a dependency from an untrusted origin can inject unreviewed code".to_owned(),
            patch: None,
        });
    }
    if !looks_pinned(origin) {
        return BrokerOutcome::Decision(ProposedDecision {
            call_id: intent.id.clone(),
            summary: format!(
                "dependency `{name}` origin `{origin}` is not an exact, pinned revision"
            ),
            why: "an unpinned or wildcard origin can resolve to an unreviewed revision".to_owned(),
            patch: None,
        });
    }
    BrokerOutcome::Request(DependencyRequest {
        call_id: intent.id.clone(),
        name,
        origin: origin.to_owned(),
        reason: Some("exact, pinned, non-private origin".to_owned()),
    })
}

/// Model-facing descriptors for the closed authoring tool set. The schemas mirror
/// exactly what the broker accepts, so a conforming model never proposes an
/// intent the broker must drop on a shape error.
pub fn authoring_tool_definitions() -> Vec<ToolDefinition> {
    vec![
        ToolDefinition {
            name: "read_file".to_owned(),
            description: "Read a file in the working scope with 1-based line numbers. \
             Read the relevant range of an existing file before editing it."
                .to_owned(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Working-scope path, exact context artifact, or listed dependency source path"
                    },
                    "start_line": {
                        "type": "integer",
                        "description": "Optional 1-based first line to read (defaults to 1)"
                    },
                    "end_line": {
                        "type": "integer",
                        "description": "Optional 1-based last line to read (inclusive; defaults to start_line + 1199)"
                    },
                    "search": {
                        "type": "string",
                        "description": "Optional substring to search for inside the file; returns matching lines with surrounding context and 1-based line numbers"
                    },
                    "start_byte": {
                        "type": "integer",
                        "minimum": 0,
                        "description": "Optional zero-based offset for reading large dependency source files in pages; omit line and search options"
                    },
                    "max_bytes": {
                        "type": "integer",
                        "minimum": 4,
                        "maximum": dependencies::MAX_SOURCE_PAGE_BYTES,
                        "description": "Optional smaller byte page (defaults to 4096); use only with start_byte"
                    }
                },
                "required": ["path"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "list_files".to_owned(),
            description: "List files and directories in the working scope when the target path \
             is unknown. For a known file, read its relevant lines directly."
                .to_owned(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "path": {
                        "type": "string",
                        "description": "Component-relative directory (defaults to \".\") or a dependency source directory named in the instructions"
                    },
                    "prefix": {
                        "type": "string",
                        "description": "Optional filename prefix to narrow a dependency directory listing"
                    }
                },
                "additionalProperties": false
            }),
        },
        search::definition(),
        ToolDefinition {
            name: "write_file".to_owned(),
            description:
                "Create or overwrite a single file in the task's writable directories with \
             the exact supplied content."
                    .to_owned(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "destination": {
                        "type": "string",
                        "description": "Relative path within a writable directory; the parent directory must exist"
                    },
                    "content": {
                        "type": "string",
                        "description": "Exact new file content"
                    }
                },
                "required": ["destination", "content"],
                "additionalProperties": false
            }),
        },
        ToolDefinition {
            name: "edit_file".to_owned(),
            description:
                "Replace one exact substring in an existing file in a writable directory. \
             Use a short, unique excerpt from a focused read. Same-file edits in one turn \
             apply in order as one batch; a rejected batch writes nothing."
                    .to_owned(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "destination": {
                        "type": "string",
                        "description": "Component-relative path of the existing file"
                    },
                    "replace": {
                        "type": "string",
                        "description": "Exact substring; must occur exactly once after any preceding edits to this file in this turn."
                    },
                    "content": {
                        "type": "string",
                        "description": "Replacement text; empty deletes the occurrence"
                    }
                },
                "required": ["destination", "replace", "content"],
                "additionalProperties": false
            }),
        },
        decision::definition(),
        ToolDefinition {
            name: "request_dependency".to_owned(),
            description: "Request a new or changed dependency by exact public version or \
             pinned origin. This records a proposal; it does not fetch or authorize a \
             change. Use `request_information` for a missing fact or artifact instead."
                .to_owned(),
            parameters: serde_json::json!({
                "type": "object",
                "properties": {
                    "name": {
                        "type": "string",
                        "description": "Crate or spec identity requested"
                    },
                    "origin": {
                        "type": "string",
                        "description": "Exact, pinned origin: a registry revision (1.2.3) or a public VCS URL with ?rev= or ?tag="
                    }
                },
                "required": ["name", "origin"],
                "additionalProperties": false
            }),
        },
        information::definition(),
        report::definition(),
    ]
}

/// Extract a required string argument. Missing or wrong-type arguments are drop
/// reasons, not panics. Set `allow_empty` to accept the empty string (used for
/// `edit_file` content, where empty means deletion).
fn string_arg(
    obj: &serde_json::Map<String, serde_json::Value>,
    key: &str,
    allow_empty: bool,
) -> Result<String, String> {
    match obj.get(key) {
        Some(serde_json::Value::String(value)) if !value.is_empty() || allow_empty => {
            Ok(value.clone())
        }
        Some(serde_json::Value::String(_)) => {
            Err(format!("argument `{key}` must be a non-empty string"))
        }
        Some(_) => Err(format!("argument `{key}` must be a string")),
        None => Err(format!("missing required argument `{key}`")),
    }
}

pub(super) fn component_relative(path: &str) -> Result<&str, String> {
    let candidate = Path::new(path);
    if !candidate.is_absolute() {
        return Ok(path);
    }
    let relative = candidate
        .strip_prefix("/workspace/component")
        .ok()
        .and_then(Path::to_str)
        .ok_or_else(|| {
            format!("path `{path}` must be relative or inside `/workspace/component`")
        })?;
    Ok(if relative.is_empty() { "." } else { relative })
}

/// Normalize a destination to a component-root-anchored path, rejecting
/// other absolute paths, `..`, protected documents, non-writable roots, over-deep paths,
/// and any escape from the component root. Reused by the effect applier so host
/// authorization and in-sandbox application share one normalization.
pub(crate) fn normalize_destination(
    component_root: &Path,
    destination: &str,
    policy: &BrokerPolicy,
) -> Result<PathBuf, String> {
    if destination.is_empty() {
        return Err("destination is empty".to_owned());
    }
    let relative = component_relative(destination)?;

    // Rebuild the destination under the component root, rejecting any component
    // that is not a normal path segment. This both validates and canonicalizes the
    // path in a single pass, so a `..` or `.` segment is refused before it can be
    // joined.
    let mut resolved = PathBuf::from(component_root);
    let mut depth = 0usize;
    for component in Path::new(relative).components() {
        match component {
            Component::Normal(part) => {
                resolved.push(part);
                depth += 1;
            }
            Component::CurDir => {
                return Err(format!(
                    "destination `{destination}` must not reference `.`"
                ));
            }
            Component::ParentDir => {
                return Err(format!("destination `{destination}` must not contain `..`"));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "destination `{destination}` is not a relative component path"
                ));
            }
        }
    }
    if depth == 0 {
        return Err("destination resolves to the component root".to_owned());
    }

    let filename = resolved
        .file_name()
        .and_then(|name| name.to_str())
        .map(|value| value.to_owned())
        .unwrap_or_default();
    if PROTECTED_DOCUMENTS.contains(&filename.as_str()) {
        return Err(format!(
            "destination `{destination}` names a protected intent document; only reads are allowed"
        ));
    }

    if depth > policy.max_destination_depth {
        return Err(format!(
            "destination `{destination}` (depth {}) exceeds the {}-depth bound",
            depth, policy.max_destination_depth
        ));
    }

    if !resolved.starts_with(component_root) {
        return Err(format!(
            "destination `{destination}` escapes the component root"
        ));
    }

    let under_writable = policy
        .writable_roots
        .iter()
        .any(|root| resolved.starts_with(component_root.join(root)));
    if !under_writable {
        return Err(format!(
            "destination `{destination}` is not under a writable root {:?}",
            policy.writable_roots
        ));
    }

    if policy.flat_contract_suite {
        let suite = component_root.join("tests");
        let name = resolved
            .strip_prefix(suite)
            .ok()
            .and_then(crate::contract_tests::only_name)
            .ok_or(
                "destination is not under a writable root: use `tests/<file>` in this flat suite",
            )?;
        return Ok(component_root.join(name));
    }
    Ok(resolved)
}

/// Render a resolved component-anchored path back to its component-relative form.
fn normalized_relative(component_root: &Path, resolved: &Path) -> String {
    resolved
        .strip_prefix(component_root)
        .map(|rel| rel.display().to_string())
        .unwrap_or_else(|_| resolved.display().to_string())
}

fn authoring_relative(root: &Path, path: &Path, flat: bool) -> String {
    let relative = normalized_relative(root, path);
    if flat {
        format!("tests/{relative}")
    } else {
        relative
    }
}

/// Compute the `sha256:hex` content identity of authored bytes, honoring the
/// per-effect content bound. Returns `(identity, byte_len)` or a drop reason.
fn content_identity(content: &str, policy: &BrokerPolicy) -> Result<(String, usize), String> {
    content_identity_bytes(content.as_bytes(), policy)
}

/// Compute the `sha256:hex` content identity of authored bytes, honoring the
/// per-effect content bound. Returns `(identity, byte_len)` or a drop reason.
fn content_identity_bytes(bytes: &[u8], policy: &BrokerPolicy) -> Result<(String, usize), String> {
    if bytes.len() > policy.max_content_bytes {
        return Err(format!(
            "content exceeds the {}-byte per-effect bound",
            policy.max_content_bytes
        ));
    }
    Ok((identity_of(bytes), bytes.len()))
}

fn identity_of(bytes: &[u8]) -> String {
    format!("sha256:{}", hex_encode(Sha256::digest(bytes)))
}

/// Replaces the single occurrence of `needle` in `haystack` with `replacement`.
/// Returns `None` when `needle` does not occur (callers bound the count first),
/// so the replacement cannot silently no-op or hit an unintended occurrence.
fn replace_single_occurrence(
    haystack: &[u8],
    needle: &[u8],
    replacement: &[u8],
) -> Option<Vec<u8>> {
    let position = haystack
        .windows(needle.len())
        .position(|window| window == needle)?;
    let mut result = haystack.to_vec();
    result.splice(
        position..position + needle.len(),
        replacement.iter().copied(),
    );
    Some(result)
}

/// Classify a resolved destination for `write_file`: a symlink or a non-regular
/// file is refused, a missing destination requires a real existing parent directory,
/// and an existing regular file is a modify.
fn classify_write_destination(resolved: &Path) -> Result<EffectOp, String> {
    match fs::symlink_metadata(resolved) {
        Ok(metadata) if metadata.file_type().is_symlink() => Err(format!(
            "destination `{}` is a symbolic link",
            resolved.display()
        )),
        Ok(metadata) if metadata.is_file() => Ok(EffectOp::Modify),
        Ok(_) => Err(format!(
            "destination `{}` exists and is not a regular file",
            resolved.display()
        )),
        Err(source) if source.kind() == std::io::ErrorKind::NotFound => {
            match resolved
                .parent()
                .and_then(|parent| fs::symlink_metadata(parent).ok())
            {
                Some(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
                    Ok(EffectOp::Create)
                }
                _ => Err(format!(
                    "parent directory of `{}` is missing or not a real directory",
                    resolved.display()
                )),
            }
        }
        Err(source) => Err(format!(
            "destination `{}` cannot be inspected: {source}",
            resolved.display()
        )),
    }
}

/// Authorize a `write_file` intent.
fn authorize_write(
    component_root: &Path,
    intent: &ToolIntent,
    obj: &serde_json::Map<String, serde_json::Value>,
    policy: &BrokerPolicy,
) -> Result<CheckedIntent, String> {
    let destination = string_arg(obj, "destination", false)?;
    let content = string_arg(obj, "content", false)?;
    let resolved = normalize_destination(component_root, &destination, policy)?;
    let op = classify_write_destination(&resolved)?;
    let (content_identity, byte_len) = content_identity(&content, policy)?;

    Ok(CheckedIntent {
        call_id: intent.id.clone(),
        tool: "write_file".to_owned(),
        op,
        destination: authoring_relative(component_root, &resolved, policy.flat_contract_suite),
        content_identity,
        edit: None,
        content_bytes: byte_len,
        purpose: format!("authoring: {}", intent.id),
        execution_tier: crate::agn::ExecutionTier::Sandboxed,
    })
}

/// Compose exact replacements before authorizing any write to this destination.
/// Maximum `edit_file` calls for one destination in a single batch.
const MAX_EDITS_PER_FILE: usize = 64;

fn authorize_edit_batch(
    component_root: &Path,
    resolved: &Path,
    calls: &[&ToolIntent],
    policy: &BrokerPolicy,
) -> Result<CheckedIntent, String> {
    let (first, siblings) = calls.split_first().ok_or("empty edit batch")?;
    let destination = authoring_relative(component_root, resolved, policy.flat_contract_suite);
    if calls.iter().any(|call| call.name != "edit_file") {
        return Err(format!(
            "`{destination}` mixes `write_file` and `edit_file`; choose one or use separate turns"
        ));
    }
    if calls.len() > MAX_EDITS_PER_FILE {
        return Err(format!(
            "`{destination}` exceeds the {MAX_EDITS_PER_FILE}-edit batch bound; split across turns"
        ));
    }
    apply::verify_no_follow_ancestors(component_root, resolved.parent().map(Path::to_path_buf))
        .map_err(|error| error.to_string())?;
    let limit = policy.max_content_bytes.min(MAX_CONTENT_BYTES);
    let mut image = crate::file_io::read_text_bounded(resolved, limit)
        .map_err(|source| format!("edit destination `{destination}` cannot be read: {source}"))?;
    let (starting_revision, _) = content_identity(&image, policy)?;
    let rust = resolved.extension().is_some_and(|ext| ext == "rs");
    let mut work_bytes = 0usize;
    for (index, call) in calls.iter().enumerate() {
        let obj = call
            .arguments
            .as_object()
            .ok_or("edit arguments must be an object")?;
        if obj
            .get("_malformed_arguments_error")
            .and_then(serde_json::Value::as_str)
            .is_some()
        {
            return Err(format!(
                "edit {} on `{destination}` has malformed arguments",
                index + 1
            ));
        }
        warn_extra_tool_arguments(&call.name, obj);
        let replacement = string_arg(obj, "replace", false)?;
        let content = string_arg(obj, "content", true)?;
        let match_error = |detail: &str| {
            format!(
                "edit {} on `{destination}`: `replace` must occur exactly once after preceding edits; {detail}",
                index + 1
            )
        };
        let start = image.find(&replacement).ok_or_else(|| match_error(
            "found no match; copy the exact text, including whitespace, from the current file or from the result of an earlier edit",
        ))?;
        // Start the second search one character later to catch overlapping matches.
        let next = image.ceil_char_boundary(start + 1);
        if image[next..].contains(&replacement) {
            return Err(match_error(
                "found multiple matches; include more surrounding lines in `replace`",
            ));
        }
        let size = (image.len() - replacement.len()).saturating_add(content.len());
        if size > limit {
            return Err(format!(
                "edit {} on `{destination}` exceeds the {limit}-byte content bound",
                index + 1
            ));
        }
        work_bytes = work_bytes.saturating_add(image.len().max(size));
        if work_bytes > policy.max_plan_content_bytes {
            return Err(format!(
                "edit batch on `{destination}` exceeds the plan byte bound; split across turns"
            ));
        }
        if rust
            && let Some((symbol, line)) =
                find_duplicate_rust_top_level_symbol(&image, &replacement, &content)
        {
            return Err(format!(
                "top-level item `{symbol}` is ALREADY defined in `{destination}` (around line {line}); reread the existing definition instead of adding a duplicate"
            ));
        }
        image.replace_range(start..start + replacement.len(), &content);
    }
    let (content_identity, byte_len) = content_identity(&image, policy)?;
    Ok(CheckedIntent {
        call_id: first.id.clone(),
        tool: "edit_file".to_owned(),
        op: EffectOp::Modify,
        destination,
        content_identity,
        edit: Some(CheckedEdit {
            starting_revision,
            content: image,
            sibling_calls: siblings.iter().map(|call| call.id.clone()).collect(),
            work_bytes,
        }),
        content_bytes: byte_len,
        purpose: format!("authoring: {}", first.id),
        execution_tier: crate::agn::ExecutionTier::Sandboxed,
    })
}

const EXCLUDED_READ_DIRS: &[&str] = &[".git", ".kvist", ".kvist-attempts", "target"];
const MAX_READ_SLICE_BYTES: usize = 128 * 1024;
const DEFAULT_READ_LINES: usize = 1200;
const MAX_LIST_ENTRIES: usize = 1024;
const MAX_LIST_DEPTH: usize = 16;
const MAX_LIST_VISITS: usize = 8192;
const LIST_SCAN_TIME: std::time::Duration = std::time::Duration::from_secs(5);

fn check_manifest_decision(
    component_root: &Path,
    intent: &ToolIntent,
    obj: &serde_json::Map<String, serde_json::Value>,
) -> Option<BrokerOutcome> {
    let destination = obj.get("destination").and_then(serde_json::Value::as_str)?;
    let normalized = component_relative(destination.trim())
        .ok()?
        .trim_start_matches("./");
    if normalized != "Cargo.toml" {
        return None;
    }
    let content = obj
        .get("content")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default();
    let replace = obj.get("replace").and_then(serde_json::Value::as_str);
    let existing = fs::read_to_string(component_root.join("Cargo.toml")).unwrap_or_default();
    let proposed = match replace {
        Some(before) => {
            if let Some(replaced) = replace_single_occurrence(
                existing.as_bytes(),
                before.as_bytes(),
                content.as_bytes(),
            ) {
                String::from_utf8_lossy(&replaced).into_owned()
            } else {
                format!("--- Cargo.toml (replace)\n{before}\n+++ Cargo.toml (with)\n{content}")
            }
        }
        None => content.to_owned(),
    };
    if !existing.is_empty() && proposed == existing {
        return Some(BrokerOutcome::Read(ReadRecord {
            outcome: ReadOutcome::Advisory,
            call_id: intent.id.clone(),
            tool: intent.name.clone(),
            path: "Cargo.toml".to_owned(),
            content: "`Cargo.toml` already has that exact content; this does not count as a change. Submit `report_result` after a useful authorized edit, and Kvist will run the approved verification.".to_owned(),
        }));
    }
    // A `[[test]]` path rewrite that contradicts the registration
    // rule is not a human decision: the host suite location is fixed
    // by `contract_tests::registered`, and the flat `tests/` view is
    // a projection of it. Refuse deterministically with the correct
    // path instead of pausing the task for a decision the agent
    // cannot act on. Dependency/version changes still escalate.
    if let Some(refusal) = manifest_path_refusal(&existing, &proposed) {
        return Some(BrokerOutcome::Read(ReadRecord {
            outcome: ReadOutcome::Advisory,
            call_id: intent.id.clone(),
            tool: intent.name.clone(),
            path: "Cargo.toml".to_owned(),
            content: refusal,
        }));
    }
    let mut patch = if !existing.is_empty() {
        format_line_diff("Cargo.toml", &existing, &proposed)
    } else {
        proposed
    };
    if patch.len() > MAX_PATCH_BYTES {
        patch.truncate(patch.floor_char_boundary(MAX_PATCH_BYTES));
    }
    Some(BrokerOutcome::Decision(ProposedDecision {
        call_id: intent.id.clone(),
        summary: "Proposed modification to component Cargo.toml".to_owned(),
        why: "The agent proposed modifying `Cargo.toml`, which is outside the automatic `src/` and `tests/` write scope because manifest and dependency changes require human review. Inspect the proposed `Cargo.toml` diff and decide whether to approve it or redirect the task.".to_owned(),
        patch: (!patch.is_empty()).then_some(patch),
    }))
}

/// Detect a proposed `[[test]]` entry whose `path` differs from the
/// existing one while the existing manifest is a valid TOML table.
/// Returns a refusal naming the registered path to keep. A parse
/// failure, a missing existing entry, or a proposal that keeps the
/// same `path` (e.g. a dependency change) returns `None`, leaving
/// the normal decision escalation in place.
fn manifest_path_refusal(existing: &str, proposed: &str) -> Option<String> {
    let existing_value: toml::Value = toml::from_str(existing).ok()?;
    let proposed_value: toml::Value = toml::from_str(proposed).ok()?;
    let path_of = |value: &toml::Value| -> Option<String> {
        value
            .get("test")?
            .as_array()?
            .iter()
            .find(|target| {
                target.get("name").and_then(toml::Value::as_str) == Some("kvist-contract")
            })
            .and_then(|target| target.get("path"))
            .and_then(toml::Value::as_str)
            .map(str::to_owned)
    };
    let current = path_of(&existing_value)?;
    let new = path_of(&proposed_value)?;
    if current == new {
        return None;
    }
    Some(format!(
        "Refused: the `kvist-contract` test target must stay registered at `{current}` (the host suite location fixed by the registration rule). Your `tests/` view is a flat projection of that suite, not its host location; do not rewrite the manifest to match the projection. Edit the suite through `tests/<file>` and leave Cargo.toml unchanged."
    ))
}

fn format_line_diff(label: &str, before: &str, after: &str) -> String {
    let old_lines: Vec<&str> = before.lines().collect();
    let new_lines: Vec<&str> = after.lines().collect();
    let mut prefix = 0;
    while prefix < old_lines.len()
        && prefix < new_lines.len()
        && old_lines[prefix] == new_lines[prefix]
    {
        prefix += 1;
    }
    let mut old_end = old_lines.len();
    let mut new_end = new_lines.len();
    while old_end > prefix && new_end > prefix && old_lines[old_end - 1] == new_lines[new_end - 1] {
        old_end -= 1;
        new_end -= 1;
    }
    let ctx_start = prefix.saturating_sub(2);
    let mut diff = format!(
        "--- a/{label}\n+++ b/{label}\n@@ -{},{} +{},{} @@\n",
        ctx_start + 1,
        old_end.saturating_sub(ctx_start),
        ctx_start + 1,
        new_end.saturating_sub(ctx_start)
    );
    for line in &old_lines[ctx_start..prefix] {
        diff.push_str(&format!(" {line}\n"));
    }
    for line in &old_lines[prefix..old_end] {
        diff.push_str(&format!("-{line}\n"));
    }
    for line in &new_lines[prefix..new_end] {
        diff.push_str(&format!("+{line}\n"));
    }
    let suffix_end = (old_end + 2).min(old_lines.len());
    for line in &old_lines[old_end..suffix_end] {
        diff.push_str(&format!(" {line}\n"));
    }
    diff
}

fn check_write_noop_or_destructive_overwrite(
    component_root: &Path,
    intent: &ToolIntent,
    obj: &serde_json::Map<String, serde_json::Value>,
    flat: bool,
) -> Option<BrokerOutcome> {
    let destination = obj.get("destination").and_then(serde_json::Value::as_str)?;
    let content = obj.get("content").and_then(serde_json::Value::as_str)?;
    let (resolved, rel) = resolve_safe_read_path(component_root, destination, false, flat).ok()?;
    if flat && !fs::symlink_metadata(&resolved).ok()?.is_file() {
        return None;
    }
    let existing = fs::read_to_string(&resolved).ok()?;
    if existing == content {
        return Some(BrokerOutcome::Read(ReadRecord {
            outcome: ReadOutcome::Advisory,
            call_id: intent.id.clone(),
            tool: "write_file".to_owned(),
            path: rel.clone(),
            content: format!(
                "`{rel}` already has that exact content; this does not count as a change. Submit `report_result` after a useful authorized edit, and Kvist will run the approved verification."
            ),
        }));
    }
    if !flat
        && resolved.starts_with(component_root.join("src"))
        && existing.len() >= 256
        && content.len().saturating_mul(2) < existing.len()
    {
        return Some(BrokerOutcome::Read(ReadRecord {
            outcome: ReadOutcome::Failed,
            call_id: intent.id.clone(),
            tool: "write_file".to_owned(),
            path: rel.clone(),
            content: format!(
                "refused destructive overwrite of existing module `{rel}` ({} bytes -> {} bytes). Do not replace existing `src/` modules with stubs; call `read_file` on `{rel}` and use `edit_file` for targeted changes.",
                existing.len(),
                content.len()
            ),
        }));
    }
    None
}

/// Recognizes clear current blockers, excluding quoted/fenced or negated claims.
/// This is operational evidence, not a semantic completion determination.
pub(crate) fn explicit_incomplete_report(report: &str) -> bool {
    let phrases = [
        "remains unfinished",
        "is unfinished",
        "unfinished work",
        "is incomplete",
        "remains incomplete",
        "is not complete",
        "partially complete",
        "only partial",
        "partial completion",
        "unable to complete",
        "cannot complete",
        "could not complete",
        "remains absent",
        "still absent",
        "still missing",
        "remains missing",
        "unresolved blocker",
        "blocked on",
        "blocked by",
        "blocked:",
        "remains outstanding",
        "still outstanding",
        "remaining required",
        "remaining work",
        "remaining implementation",
        "remains to",
    ];
    let mut fence = None;
    for line in report.lines().map(str::trim_start) {
        if line.starts_with('>') {
            continue;
        }
        if let Some(marker) = fence {
            if line.starts_with(marker) {
                fence = None;
            }
            continue;
        }
        if let Some(marker) = ["```", "~~~"]
            .into_iter()
            .find(|marker| line.starts_with(marker))
        {
            fence = Some(marker);
            continue;
        }
        let mut lower = String::with_capacity(line.len());
        let mut quote = None;
        let mut quote_start = None;
        let mut escaped = false;
        let mut previous = None;
        for (index, ch) in line.char_indices() {
            if let Some(end) = quote {
                if escaped {
                    escaped = false;
                } else if ch == '\\' {
                    escaped = true;
                } else if ch == end {
                    quote = None;
                    quote_start = None;
                }
            } else {
                let end = match ch {
                    '"' | '`' => Some(ch),
                    '\'' | '\u{2018}' if !matches!(previous, Some(c) if char::is_alphanumeric(c)) => {
                        Some(if ch == '\'' { '\'' } else { '\u{2019}' })
                    }
                    '\u{201c}' => Some('\u{201d}'),
                    _ => None,
                };
                if let Some(end) = end {
                    quote = Some(end);
                    quote_start = Some(index + ch.len_utf8());
                    lower.push(' ');
                } else {
                    lower.push(ch.to_ascii_lowercase());
                }
            }
            previous = Some(ch);
        }
        if let Some(start) = quote_start {
            lower.extend(line[start..].chars().map(|ch| ch.to_ascii_lowercase()));
        }
        if phrases.iter().any(|phrase| {
            lower.match_indices(phrase).any(|(index, _)| {
                let prefix = lower[..index].trim_end();
                !matches!(
                    prefix.split_whitespace().next_back(),
                    Some("no" | "not" | "nothing")
                ) && !prefix.ends_with("no longer")
            })
        }) {
            return true;
        }
    }
    false
}

fn warn_extra_tool_arguments(tool: &str, obj: &serde_json::Map<String, serde_json::Value>) {
    let known: &[&str] = match tool {
        "read_file" => &[
            "path",
            "start_line",
            "end_line",
            "search",
            "start_byte",
            "max_bytes",
        ],
        "list_files" => &["path", "prefix"],
        "search_files" => &["path", "query", "file_pattern"],
        "write_file" => &["destination", "content"],
        "edit_file" => &["destination", "replace", "content"],
        "request_dependency" => &["name", "origin", "reason"],
        _ => &[],
    };
    for (key, value) in obj {
        if !known.contains(&key.as_str()) {
            let mut preview = value.to_string();
            if preview.len() > 160 {
                preview.truncate(preview.floor_char_boundary(160));
                preview.push_str("...");
            }
            tracing::warn!(
                tool,
                argument = %key,
                value_preview = %preview,
                "authoring tool call included an unrecognized argument field; ignoring extra field and continuing"
            );
        }
    }
}

fn extract_top_level_rust_symbol(line: &str) -> Option<String> {
    if line.starts_with(' ') || line.starts_with('\t') {
        return None;
    }
    let mut rest = line.trim_start();
    if let Some(after_pub) = rest.strip_prefix("pub ") {
        rest = after_pub.trim_start();
    } else if let Some(after_pub_crate) = rest.strip_prefix("pub(crate) ") {
        rest = after_pub_crate.trim_start();
    } else if let Some(after_pub_super) = rest.strip_prefix("pub(super) ") {
        rest = after_pub_super.trim_start();
    }
    for kw in [
        "async fn ",
        "unsafe fn ",
        "const fn ",
        "fn ",
        "struct ",
        "enum ",
    ] {
        if let Some(after_kw) = rest.strip_prefix(kw) {
            let ident: String = after_kw
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
                .collect();
            if !ident.is_empty() {
                let kind = kw.split_whitespace().last().unwrap_or("item");
                return Some(format!("{kind} {ident}"));
            }
        }
    }
    None
}

fn find_duplicate_rust_top_level_symbol(
    existing: &str,
    replacement: &str,
    content: &str,
) -> Option<(String, usize)> {
    let replaced_symbols: std::collections::BTreeSet<String> = replacement
        .lines()
        .filter_map(extract_top_level_rust_symbol)
        .collect();
    let added_symbols: Vec<String> = content
        .lines()
        .filter_map(extract_top_level_rust_symbol)
        .filter(|sym| !replaced_symbols.contains(sym))
        .collect();
    if added_symbols.is_empty() {
        return None;
    }
    for (idx, line) in existing.lines().enumerate() {
        if let Some(sym) = extract_top_level_rust_symbol(line)
            && added_symbols.contains(&sym)
        {
            return Some((sym, idx + 1));
        }
    }
    None
}

fn resolve_safe_read_path(
    component_root: &Path,
    raw_path: &str,
    allow_root: bool,
    flat: bool,
) -> Result<(PathBuf, String), String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err("path must be non-empty".to_owned());
    }
    let trimmed = component_relative(trimmed)?;
    if flat {
        let path = Path::new(trimmed);
        if allow_root && matches!(trimmed, "." | "tests" | "tests/") {
            return Ok((component_root.to_owned(), "tests".into()));
        }
        // The flat view is a projection of the host suite at
        // `tests/<component>/`. Agents naturally guess the host shape
        // (`tests/maerg/contract.rs`), so accept that spelling and
        // normalize it to the flat `tests/<file>` view instead of
        // denying the read. Only a single file below `tests/` (after
        // dropping one component directory) is accepted.
        let rest = path.strip_prefix("tests").map_err(|_| {
            "this flat suite exposes only `tests/<file>` paths (or \
             `tests/<component>/<file>`; both are the same flat view)"
                .to_owned()
        })?;
        let name = match crate::contract_tests::only_name(rest) {
            Some(name) => name,
            None => {
                let mut parts = rest.components();
                match (parts.next(), parts.next(), parts.next()) {
                    (Some(Component::Normal(_)), Some(Component::Normal(name)), None) => name,
                    _ => {
                        return Err("this flat suite exposes only `tests/<file>` paths (or \
                             `tests/<component>/<file>`; both are the same flat view)"
                            .to_owned());
                    }
                }
            }
        };
        let name = name.to_str().ok_or("path must be valid UTF-8")?;
        if EXCLUDED_READ_DIRS.contains(&name) {
            return Err("path is excluded from authoring".into());
        }
        let resolved = component_root.join(name);
        match fs::symlink_metadata(&resolved) {
            Ok(metadata) if !metadata.is_file() || crate::filesystem::is_link_like(&metadata) => {
                return Err("only regular files in this suite may be inspected".into());
            }
            Ok(_) => {}
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(format!("cannot inspect suite path: {error}")),
        }
        return Ok((resolved, format!("tests/{name}")));
    }
    let mut resolved = PathBuf::from(component_root);
    let mut rel_parts = Vec::new();
    for component in Path::new(trimmed).components() {
        match component {
            Component::CurDir => {}
            Component::Normal(part) => {
                let name = part
                    .to_str()
                    .ok_or_else(|| "path must be valid UTF-8".to_owned())?;
                if EXCLUDED_READ_DIRS.contains(&name) {
                    return Err(format!(
                        "path `{trimmed}` accesses excluded directory `{name}`"
                    ));
                }
                resolved.push(part);
                rel_parts.push(name.to_owned());
                if rel_parts.len() > MAX_DESTINATION_DEPTH {
                    return Err(format!(
                        "path `{trimmed}` exceeds the {MAX_DESTINATION_DEPTH}-depth bound"
                    ));
                }
                if let Ok(metadata) = fs::symlink_metadata(&resolved)
                    && metadata.file_type().is_symlink()
                {
                    return Err(format!("path `{trimmed}` traverses a symbolic link"));
                }
            }
            Component::ParentDir => {
                return Err(format!("path `{trimmed}` must not contain `..`"));
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!(
                    "path `{trimmed}` must be relative to the component"
                ));
            }
        }
    }
    if rel_parts.is_empty() && !allow_root {
        return Err("path must name a file inside the component".to_owned());
    }
    let rel = if rel_parts.is_empty() {
        ".".to_owned()
    } else {
        rel_parts.join("/")
    };
    Ok((resolved, rel))
}

fn authorize_read_file(
    component_root: &Path,
    intent: &ToolIntent,
    obj: &serde_json::Map<String, serde_json::Value>,
    documents: &BTreeMap<&str, String>,
    flat: bool,
) -> Result<ReadRecord, String> {
    let raw_path = string_arg(obj, "path", false)?;
    if let Some(alias) = documents
        .get_key_value(raw_path.as_str())
        .or_else(|| documents.get_key_value(component_relative(&raw_path).ok()?))
    {
        return Ok(render_file_page(
            intent,
            obj,
            (*alias.0).to_owned(),
            alias.1,
        ));
    }
    let (resolved, rel) = resolve_safe_read_path(component_root, &raw_path, false, flat)?;
    if let Some(text) = documents.get(rel.as_str()) {
        return Ok(render_file_page(intent, obj, rel, text));
    }

    let metadata = match fs::symlink_metadata(&resolved) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ReadRecord {
                outcome: ReadOutcome::Failed,
                call_id: intent.id.clone(),
                tool: "read_file".to_owned(),
                path: rel.clone(),
                content: format!(
                    "error: file `{rel}` does not exist; call `list_files` to see existing files."
                ),
            });
        }
        Err(error) => {
            return Err(format!("cannot inspect `{rel}`: {error}"));
        }
    };
    if metadata.file_type().is_symlink() {
        return Err(format!("path `{rel}` is a symbolic link"));
    }
    if !metadata.is_file() {
        return Ok(ReadRecord {
            outcome: ReadOutcome::Failed,
            call_id: intent.id.clone(),
            tool: "read_file".to_owned(),
            path: rel.clone(),
            content: format!(
                "error: `{rel}` is a directory, not a regular file; use `list_files`."
            ),
        });
    }
    if metadata.len() > MAX_CONTENT_BYTES as u64 {
        return Err(format!(
            "file `{rel}` exceeds the {MAX_CONTENT_BYTES}-byte read bound"
        ));
    }
    let text = crate::file_io::read_text_bounded(&resolved, MAX_CONTENT_BYTES)
        .map_err(|error| format!("file `{rel}` could not be read as UTF-8: {error}"))?;
    Ok(render_file_page(intent, obj, rel, &text))
}

fn render_file_page(
    intent: &ToolIntent,
    obj: &serde_json::Map<String, serde_json::Value>,
    rel: String,
    text: &str,
) -> ReadRecord {
    let start_line = obj
        .get("start_line")
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(1)
        .max(1) as usize;
    let end_line = obj
        .get("end_line")
        .and_then(serde_json::Value::as_u64)
        .map(|line| (line as usize).max(start_line))
        .unwrap_or_else(|| start_line.saturating_add(DEFAULT_READ_LINES - 1));
    let lines: Vec<&str> = text.lines().collect();
    let total_lines = lines.len();
    if total_lines == 0 {
        return ReadRecord {
            outcome: ReadOutcome::Inspection,
            call_id: intent.id.clone(),
            tool: "read_file".to_owned(),
            path: rel.clone(),
            content: format!("File: {rel} (empty, 0 lines)\n"),
        };
    }
    if let Some(query) = obj
        .get("search")
        .and_then(serde_json::Value::as_str)
        .map(str::trim)
        .filter(|q| !q.is_empty())
    {
        let mut match_lines = Vec::new();
        for (idx, line) in lines.iter().enumerate() {
            if line.contains(query) {
                match_lines.push(idx + 1);
            }
        }
        if match_lines.is_empty() {
            return ReadRecord {
                outcome: ReadOutcome::Inspection,
                call_id: intent.id.clone(),
                tool: "read_file".to_owned(),
                path: rel.clone(),
                content: format!(
                    "File: {rel} ({total_lines} lines) — no occurrences of `{query}` found.\n"
                ),
            };
        }
        let mut out = format!(
            "File: {rel} ({total_lines} lines) — found {} match(es) for `{query}` at line(s) {:?}:\n",
            match_lines.len(),
            match_lines
        );
        let mut printed_up_to = 0usize;
        for &m in &match_lines {
            let ctx_from = m.saturating_sub(8).max(1).max(printed_up_to + 1);
            let ctx_to = (m + 12).min(total_lines);
            if ctx_from > printed_up_to + 1 && printed_up_to > 0 {
                out.push_str("   ...\n");
            }
            for line_no in ctx_from..=ctx_to {
                let formatted = format!("{:>6}\t{}\n", line_no, lines[line_no - 1]);
                if out.len().saturating_add(formatted.len()) > MAX_READ_SLICE_BYTES {
                    break;
                }
                out.push_str(&formatted);
                printed_up_to = line_no;
            }
        }
        return ReadRecord {
            outcome: ReadOutcome::Inspection,
            call_id: intent.id.clone(),
            tool: "read_file".to_owned(),
            path: rel,
            content: out,
        };
    }
    let from = start_line.min(total_lines);
    let to = end_line.min(total_lines);
    let mut output = String::new();
    let mut last_included = from;
    for (idx, line) in lines.iter().enumerate().skip(from - 1).take(to - from + 1) {
        let formatted = format!("{:>6}\t{line}\n", idx + 1);
        if output.len().saturating_add(formatted.len()) > MAX_READ_SLICE_BYTES {
            break;
        }
        output.push_str(&formatted);
        last_included = idx + 1;
    }
    let mut header =
        format!("File: {rel} (showing lines {from}..={last_included} of {total_lines})");
    if last_included < total_lines {
        header.push_str(&format!(
            " — call read_file with start_line={} to read more",
            last_included + 1
        ));
    }
    header.push('\n');
    header.push_str(&output);
    ReadRecord {
        outcome: ReadOutcome::Inspection,
        call_id: intent.id.clone(),
        tool: "read_file".to_owned(),
        path: rel,
        content: header,
    }
}

fn authorize_list_files(
    component_root: &Path,
    intent: &ToolIntent,
    obj: &serde_json::Map<String, serde_json::Value>,
    flat: bool,
) -> Result<ReadRecord, String> {
    let raw_path = obj
        .get("path")
        .and_then(serde_json::Value::as_str)
        .filter(|value| !value.trim().is_empty())
        .unwrap_or(".");
    let (resolved, rel) = resolve_safe_read_path(component_root, raw_path, true, flat)?;
    let metadata = match fs::symlink_metadata(&resolved) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Ok(ReadRecord {
                outcome: ReadOutcome::Failed,
                call_id: intent.id.clone(),
                tool: "list_files".to_owned(),
                path: rel.clone(),
                content: format!("error: directory `{rel}` does not exist."),
            });
        }
        Err(error) => return Err(format!("cannot inspect `{rel}`: {error}")),
    };
    if metadata.file_type().is_symlink() {
        return Err(format!("path `{rel}` is a symbolic link"));
    }
    if !metadata.is_dir() {
        return Ok(ReadRecord {
            outcome: ReadOutcome::Failed,
            call_id: intent.id.clone(),
            tool: "list_files".to_owned(),
            path: rel.clone(),
            content: format!(
                "`{rel}` is a file ({} bytes); use `read_file` to read it.",
                metadata.len()
            ),
        });
    }
    let mut entries = Vec::new();
    let mut scan = ListScan::new();
    if let Err(error) =
        collect_directory_entries(component_root, &resolved, 0, &mut entries, &mut scan, flat)
    {
        let (outcome, reason) = match error {
            ListError::Io(error) => {
                return Err(format!("cannot inspect directory `{rel}`: {error}"));
            }
            ListError::VisitLimit => (
                ReadOutcome::Failed,
                format!("the {MAX_LIST_VISITS}-entry scan limit"),
            ),
            ListError::TimedOut => (
                ReadOutcome::TimedOut,
                format!("the {}-second scan deadline", LIST_SCAN_TIME.as_secs()),
            ),
        };
        return Ok(ReadRecord {
            outcome,
            call_id: intent.id.clone(),
            tool: "list_files".to_owned(),
            path: rel.clone(),
            content: format!(
                "error: listing `{rel}` reached {reason}; no complete listing is available. Use a narrower directory path or read a known relevant file."
            ),
        });
    }
    let mut output = format!(
        "Directory listing for `{rel}` ({} entries):\n",
        entries.len()
    );
    for entry in entries {
        output.push_str(&entry);
        output.push('\n');
    }
    if scan.truncated {
        output.push_str("Listing limited by entry count or depth; use a narrower directory path for more detail.\n");
    }
    Ok(ReadRecord {
        outcome: ReadOutcome::Inspection,
        call_id: intent.id.clone(),
        tool: "list_files".to_owned(),
        path: rel,
        content: output,
    })
}

struct ListScan {
    started: std::time::Instant,
    visited: usize,
    truncated: bool,
}

enum ListError {
    Io(std::io::Error),
    VisitLimit,
    TimedOut,
}

impl ListScan {
    fn new() -> Self {
        Self {
            started: std::time::Instant::now(),
            visited: 0,
            truncated: false,
        }
    }

    fn check_time(&self) -> Result<(), ListError> {
        if self.started.elapsed() >= LIST_SCAN_TIME {
            return Err(ListError::TimedOut);
        }
        Ok(())
    }

    fn visit(&mut self) -> Result<(), ListError> {
        if self.visited >= MAX_LIST_VISITS {
            return Err(ListError::VisitLimit);
        }
        self.visited += 1;
        Ok(())
    }
}

fn collect_directory_entries(
    component_root: &Path,
    dir: &Path,
    depth: usize,
    out: &mut Vec<String>,
    scan: &mut ListScan,
    flat: bool,
) -> Result<(), ListError> {
    if depth >= MAX_LIST_DEPTH || out.len() >= MAX_LIST_ENTRIES {
        scan.truncated = true;
        return Ok(());
    }
    scan.check_time()?;
    let mut read_dir = fs::read_dir(dir).map_err(ListError::Io)?;
    let mut children = Vec::new();
    loop {
        scan.check_time()?;
        let Some(entry) = read_dir.next() else {
            break;
        };
        scan.visit()?;
        children.push(entry.map_err(ListError::Io)?.path());
    }
    children.sort();
    for child in children {
        scan.check_time()?;
        if out.len() >= MAX_LIST_ENTRIES {
            scan.truncated = true;
            break;
        }
        let Some(name) = child.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if EXCLUDED_READ_DIRS.contains(&name) {
            continue;
        }
        let metadata = match fs::symlink_metadata(&child) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(ListError::Io(error)),
        };
        if metadata.file_type().is_symlink() {
            continue;
        }
        let rel = authoring_relative(component_root, &child, flat);
        if metadata.is_dir() {
            if !flat {
                out.push(format!("{rel}/"));
                collect_directory_entries(component_root, &child, depth + 1, out, scan, flat)?;
            }
        } else if metadata.is_file() {
            out.push(format!("{rel} ({} bytes)", metadata.len()));
        }
    }
    scan.check_time()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[test]
    fn manifest_path_refusal_rejects_projection_rewrites_only() {
        // The exact proposal that paused status-inspection-scaling:
        // rewriting the registered suite path to match the flat
        // projection. Refused deterministically, naming the path
        // to keep.
        let existing = "[package]\nname = \"maerg\"\n[[test]]\nname = \"kvist-contract\"\npath = \"../tests/maerg/contract.rs\"\n";
        let proposed = "[package]\nname = \"maerg\"\n[[test]]\nname = \"kvist-contract\"\npath = \"tests/contract.rs\"\n";
        let refusal = manifest_path_refusal(existing, proposed).expect("refusal");
        assert!(refusal.contains("`../tests/maerg/contract.rs`"));
        assert!(refusal.contains("flat projection"));
        // Dependency/version changes keep the path and still
        // escalate as decisions.
        let dependency = "[package]\nname = \"maerg\"\n[[test]]\nname = \"kvist-contract\"\npath = \"../tests/maerg/contract.rs\"\n[dependencies]\nserde = \"1.0\"\n";
        assert_eq!(manifest_path_refusal(existing, dependency), None);
        // Unparseable or entry-less manifests do not trigger the
        // shortcut.
        assert_eq!(manifest_path_refusal("not toml [[", proposed), None);
        assert_eq!(manifest_path_refusal(existing, "not toml [[["), None);
    }

    #[test]
    fn protected_search_returns_local_matches_without_following_links() {
        let project = tempdir().unwrap();
        let root = project.path().join("component");
        fs::create_dir_all(root.join("src/.kvist")).unwrap();
        fs::write(project.path().join("outside.rs"), "needle outside").unwrap();
        fs::write(root.join("src/lib.rs"), "not this\nneedle local\n").unwrap();
        fs::write(root.join("src/note.txt"), "needle wrong filter").unwrap();
        fs::write(root.join("src/.kvist/private.rs"), "needle private").unwrap();
        std::os::unix::fs::symlink(project.path().join("outside.rs"), root.join("src/link.rs"))
            .unwrap();
        let call = intent(
            "search_files",
            serde_json::json!({"path":"src","query":"needle","file_pattern":".rs"}),
        );
        let plan = authorize_intents(&root, &[call], &policy());
        assert!(plan.dropped.is_empty(), "{:?}", plan.dropped);
        let read = &plan.reads[0];
        assert_eq!(read.outcome, ReadOutcome::Inspection);
        assert!(read.content.contains("src/lib.rs:2: needle local"));
        for excluded in ["needle wrong filter", "needle outside", "needle private"] {
            assert!(!read.content.contains(excluded));
        }
        assert!(plan.effects.is_empty());
    }

    #[test]
    fn protected_search_reports_partial_results_for_broad_queries() {
        let project = tempdir().unwrap();
        fs::write(project.path().join("a.rs"), "needle\n".repeat(100)).unwrap();
        let call = intent(
            "search_files",
            serde_json::json!({"path":".","query":"needle"}),
        );
        let plan = authorize_intents(project.path(), &[call], &policy());
        let result = &plan.reads[0].content;
        assert!(result.starts_with("Partial search:"));
        assert!(result.contains("narrow"));
        assert!(result.contains("a.rs:32:"));
        assert!(!result.contains("a.rs:33:"));
    }

    fn intent(name: &str, args: serde_json::Value) -> ToolIntent {
        ToolIntent {
            id: "call_1".to_owned(),
            provider_id: None,
            name: name.to_owned(),
            arguments: args,
        }
    }

    #[test]
    fn malformed_reads_are_revisable_but_scope_denials_are_not() {
        let dir = tempdir().unwrap();
        for (name, args, expected) in [
            (
                "read_file",
                serde_json::json!({}),
                "missing required argument `path`",
            ),
            (
                "read_file",
                serde_json::json!({"path":"src/lib.rs","end_line":-1}),
                "`end_line`",
            ),
            (
                "read_file",
                serde_json::json!({"_malformed_arguments_error":"EOF"}),
                "malformed or truncated JSON",
            ),
            (
                "list_files",
                serde_json::json!({"path":42}),
                "`path` must be a non-empty string",
            ),
            (
                "read_file",
                serde_json::json!({"path":"/workspace/acp/spec.md"}),
                "absolute path is not a broker-readable location",
            ),
        ] {
            let plan = authorize_intents(dir.path(), &[intent(name, args)], &policy());
            assert!(plan.dropped.is_empty(), "{plan:?}");
            assert_eq!(plan.reads[0].outcome, ReadOutcome::ArgumentRevision);
            assert!(plan.reads[0].content.contains(expected), "{plan:?}");
        }
        let denied = authorize_intents(
            dir.path(),
            &[intent(
                "read_file",
                serde_json::json!({"path":"../outside.txt"}),
            )],
            &policy(),
        );
        assert!(denied.reads.is_empty(), "{denied:?}");
        assert_eq!(denied.dropped.len(), 1);
    }

    #[test]
    fn information_request_rejects_malformed_and_mixed_submissions() {
        let dir = tempdir().unwrap();
        let valid = serde_json::json!({
            "need":"Where is the fixture?","checked":"Read the task brief.","unblocks":"Write the regression."
        });
        for args in [
            serde_json::json!({"need":"Where?"}),
            serde_json::json!({"need":" ", "checked":"brief","unblocks":"test"}),
            serde_json::json!({"need":"Where?\nWhy?", "checked":"brief","unblocks":"test"}),
            serde_json::json!({"need":"é".repeat(257), "checked":"brief","unblocks":"test"}),
            serde_json::json!({"need":"Where?", "checked":"brief","unblocks":"test","path":"src"}),
        ] {
            let plan = authorize_intents(dir.path(), &[intent(information::NAME, args)], &policy());
            assert!(plan.information_request.is_none(), "{plan:?}");
            assert!(
                plan.dropped.is_empty() && plan.effects.is_empty(),
                "{plan:?}"
            );
            let [revision] = &plan.reads[..] else {
                panic!("expected format correction: {plan:?}");
            };
            assert_eq!(revision.outcome, ReadOutcome::InformationRevision);
            assert!(revision.content.contains("Example: "), "{revision:?}");
        }
        let mut calls = vec![
            intent("read_file", serde_json::json!({"path":"missing.md"})),
            write_intent("src/lib.rs", "// unchecked"),
            intent("propose_decision", serde_json::json!({})),
            intent(
                "request_dependency",
                serde_json::json!({"name":"example","origin":"1.0.0"}),
            ),
            intent(report::NAME, serde_json::json!({})),
            intent(information::NAME, valid),
        ];
        for (index, call) in calls.iter_mut().enumerate() {
            call.id = format!("call_{index}");
        }
        let plan = authorize_intents(dir.path(), &calls, &policy());
        assert_eq!(plan.dropped.len(), calls.len(), "{plan:?}");
        assert!(plan.reads.is_empty() && plan.effects.is_empty() && plan.decisions.is_empty());
        assert!(plan.dependency_requests.is_empty() && plan.result_call.is_none());
        assert!(plan.information_request.is_none());
    }

    #[test]
    fn required_input_uses_broker_read_scope() {
        let dir = tempdir().unwrap();
        fs::write(dir.path().join("reference.md"), "example").unwrap();
        fs::create_dir(dir.path().join("nested")).unwrap();
        std::os::unix::fs::symlink("reference.md", dir.path().join("link.md")).unwrap();
        let documents = BTreeMap::new();
        let deps = DependencySources::default();
        assert!(
            check_required_read(dir.path(), "reference.md", &policy(), &documents, &deps).is_ok()
        );
        for path in ["absent.md", "nested", "link.md", "../reference.md"] {
            assert!(check_required_read(dir.path(), path, &policy(), &documents, &deps).is_err());
        }
        let flat = BrokerPolicy::contract_suite();
        assert!(check_required_read(dir.path(), "reference.md", &flat, &documents, &deps).is_err());
        assert!(
            check_required_read(dir.path(), "tests/reference.md", &flat, &documents, &deps).is_ok()
        );
    }

    fn write_intent(destination: &str, content: &str) -> ToolIntent {
        intent(
            "write_file",
            serde_json::json!({ "destination": destination, "content": content }),
        )
    }

    fn edit_intent(destination: &str, replace: &str, content: &str) -> ToolIntent {
        intent(
            "edit_file",
            serde_json::json!({
                "destination": destination,
                "replace": replace,
                "content": content
            }),
        )
    }

    fn policy() -> BrokerPolicy {
        BrokerPolicy::default()
    }

    #[test]
    fn contract_author_can_edit_its_files_but_cannot_observe_or_write_child_suites() {
        let suite = tempdir().unwrap();
        fs::create_dir(suite.path().join("child")).unwrap();
        fs::write(suite.path().join("contract.rs"), "parent assertion").unwrap();
        fs::write(suite.path().join("child/contract.rs"), "child assertion").unwrap();
        let plan = authorize_intents(
            suite.path(),
            &[
                intent("list_files", serde_json::json!({})),
                intent(
                    "search_files",
                    serde_json::json!({"path":"tests","query":"assertion"}),
                ),
                intent(
                    "read_file",
                    serde_json::json!({"path":"tests/child/contract.rs"}),
                ),
                edit_intent("tests/contract.rs", "parent assertion", "new assertion"),
                write_intent("tests/child/new.rs", "child write"),
            ],
            &BrokerPolicy::contract_suite(),
        );
        // The host-shape read (`tests/child/contract.rs`) resolves to
        // the flat suite entry, so it is not dropped; only the child
        // *write* is denied. Exactly one effect (the parent edit)
        // survives.
        assert_eq!(plan.dropped.len(), 1);
        assert_eq!(plan.effects.len(), 1);
        assert_eq!(plan.effects[0].destination, "tests/contract.rs");
        assert_eq!(plan.reads.len(), 3);
        assert!(plan.reads[0].content.contains("tests/contract.rs"));
        assert!(plan.reads[1].content.contains("parent assertion"));
        assert!(plan.reads[2].content.contains("parent assertion"));
    }

    #[test]
    fn list_files_marks_a_bounded_result_page() {
        let dir = tempdir().unwrap();
        for index in 0..MAX_LIST_ENTRIES + 1 {
            fs::write(dir.path().join(format!("entry-{index:03}")), "").unwrap();
        }
        let call = intent("list_files", serde_json::json!({"path":"."}));
        let plan = authorize_intents(dir.path(), &[call], &policy());
        let result = &plan.reads[0];
        assert_eq!(result.outcome, ReadOutcome::Inspection);
        assert!(
            result
                .content
                .contains(&format!("({} entries)", MAX_LIST_ENTRIES))
        );
        assert!(result.content.contains("narrower directory path"));
        // Exactly the capped number of entry lines, header and notice aside.
        let entry_lines = result
            .content
            .lines()
            .filter(|line| line.starts_with("entry-"))
            .count();
        assert_eq!(entry_lines, MAX_LIST_ENTRIES);
    }

    #[test]
    fn directory_scan_checks_deadline_before_filesystem_access() {
        let dir = tempdir().unwrap();
        let mut scan = ListScan {
            started: std::time::Instant::now() - std::time::Duration::from_secs(5),
            visited: 0,
            truncated: false,
        };
        assert!(matches!(
            collect_directory_entries(
                dir.path(),
                &dir.path().join("missing"),
                0,
                &mut Vec::new(),
                &mut scan,
                false
            ),
            Err(ListError::TimedOut)
        ));
    }

    #[test]
    fn default_policy_writable_roots_are_src_and_tests() {
        let policy = policy();
        let expected = vec!["src".to_owned(), "tests".to_owned()];
        assert_eq!(policy.writable_roots, expected);
    }

    #[test]
    fn authorized_relative_write_becomes_checked_effect() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[write_intent("src/lib.rs", "fn main() {}")],
            &policy(),
        );
        assert_eq!(plan.effects.len(), 1);
        assert_eq!(plan.dropped_count(), 0);
        let effect = &plan.effects[0];
        assert_eq!(effect.tool, "write_file");
        assert_eq!(effect.op, EffectOp::Create);
        assert_eq!(effect.destination, "src/lib.rs");
        assert!(effect.content_identity.starts_with("sha256:"));
        assert_eq!(effect.content_bytes, "fn main() {}".len());
    }

    #[test]
    fn absolute_destination_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(dir.path(), &[write_intent("/etc/passwd", "x")], &policy());
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("relative"));
    }

    #[test]
    fn sandbox_component_paths_use_the_same_read_and_write_scope() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), "fn marker() {}\n").unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[
                intent(
                    "read_file",
                    serde_json::json!({"path":"/workspace/component/src/lib.rs"}),
                ),
                intent(
                    "list_files",
                    serde_json::json!({"path":"/workspace/component"}),
                ),
                intent(
                    "search_files",
                    serde_json::json!({"path":"/workspace/component/src","query":"marker"}),
                ),
                write_intent("/workspace/component/src/extra.rs", "fn extra() {}"),
            ],
            &policy(),
        );
        assert!(plan.dropped.is_empty(), "{plan:?}");
        assert_eq!(plan.reads.len(), 3);
        assert!(
            plan.reads
                .iter()
                .all(|read| read.outcome == ReadOutcome::Inspection)
        );
        assert!(plan.reads[2].content.contains("src/lib.rs:1:"));
        assert_eq!(plan.effects[0].destination, "src/extra.rs");

        for denied in [
            "/workspace/component-other/src/extra.rs",
            "/workspace/component/../src/extra.rs",
            "/workspace/component/src/../src/extra.rs",
            "/workspace/component/src/CONTRACT.md",
        ] {
            let plan = authorize_intents(
                dir.path(),
                &[write_intent(denied, "not applied")],
                &policy(),
            );
            assert!(plan.effects.is_empty(), "{plan:?}");
            assert_eq!(plan.dropped_count(), 1, "{plan:?}");
        }
        let flat = authorize_intents(
            dir.path(),
            &[write_intent(
                "/workspace/component/tests/check.rs",
                "fn case() {}",
            )],
            &BrokerPolicy::contract_suite(),
        );
        assert_eq!(flat.effects[0].destination, "tests/check.rs");
    }

    #[test]
    fn parent_directory_escape_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(dir.path(), &[write_intent("../secret.txt", "x")], &policy());
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains(".."));
    }

    #[test]
    fn hidden_escape_via_trailing_parent_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(dir.path(), &[write_intent("../x/../y", "z")], &policy());
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
    }

    #[test]
    fn protected_document_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[write_intent("CONTRACT.md", "changed")],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("protected"));
    }

    #[test]
    fn destination_outside_writable_root_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("docs")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[write_intent("docs/guide.md", "content")],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("writable root"));
    }

    #[test]
    fn unknown_tool_is_dropped_by_default() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let unlink = intent("unlink", serde_json::json!({ "destination": "src/x" }));
        let plan = authorize_intents(dir.path(), &[unlink], &policy());
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(
            plan.dropped[0]
                .reason
                .contains("not in the authorized authoring set")
        );
    }

    #[test]
    fn system_command_tool_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[intent(
                "shell_exec",
                serde_json::json!({ "command": "curl evil" }),
            )],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
    }

    #[test]
    fn non_object_arguments_are_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[intent(
                "write_file",
                serde_json::json!(["not", "an", "object"]),
            )],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("JSON object"));
    }

    #[test]
    fn missing_content_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[intent(
                "write_file",
                serde_json::json!({ "destination": "src/x.rs" }),
            )],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("content"));
    }

    #[test]
    fn empty_destination_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[intent(
                "write_file",
                serde_json::json!({ "destination": "", "content": "x" }),
            )],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
    }

    #[test]
    fn over_depth_destination_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let deep = format!("src/{}/deep.rs", "a/".repeat(MAX_DESTINATION_DEPTH + 1));
        let plan = authorize_intents(dir.path(), &[write_intent(&deep, "x")], &policy());
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("depth"));
    }

    #[test]
    fn oversized_content_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let big = "a".repeat(MAX_CONTENT_BYTES + 1);
        let plan = authorize_intents(dir.path(), &[write_intent("src/big.rs", &big)], &policy());
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("per-effect bound"));
    }

    #[test]
    fn edit_of_missing_file_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[edit_intent("src/absent.rs", "x", "y")],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
    }

    #[test]
    fn edit_of_existing_file_binds_result_identity() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/ex.rs"), "original").unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[edit_intent("src/ex.rs", "original", "changed")],
            &policy(),
        );
        assert_eq!(plan.effects.len(), 1);
        let effect = &plan.effects[0];
        assert_eq!(effect.op, EffectOp::Modify);
        assert!(effect.edit.is_some());
        let expected = format!("sha256:{}", hex_encode(Sha256::digest(b"changed")));
        assert_eq!(effect.content_identity, expected);
        assert_eq!(effect.content_bytes, 7);
    }

    #[test]
    fn edit_with_ambiguous_replacement_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/ex.rs"), "aa middle aa").unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[edit_intent("src/ex.rs", "aa", "b")],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("exactly once"));
    }

    #[test]
    fn edit_with_empty_content_deletes_the_occurrence() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/ex.rs"), "keep drop keep").unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[edit_intent("src/ex.rs", "drop ", "")],
            &policy(),
        );
        assert_eq!(plan.effects.len(), 1);
        let expected = format!("sha256:{}", hex_encode(Sha256::digest(b"keep keep")));
        assert_eq!(plan.effects[0].content_identity, expected);
    }

    #[test]
    fn edit_of_symlink_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("target.txt"), "outside").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            dir.path().join("target.txt"),
            dir.path().join("src/link.rs"),
        )
        .unwrap();
        #[cfg(unix)]
        let plan = authorize_intents(
            dir.path(),
            &[edit_intent("src/link.rs", "outside", "changed")],
            &policy(),
        );
        #[cfg(unix)]
        {
            assert!(plan.effects.is_empty());
            assert_eq!(plan.dropped_count(), 1);
            assert!(plan.dropped[0].reason.contains("symbolic link"));
        }
    }

    #[test]
    fn write_of_symlink_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("target.txt"), "outside").unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(
            dir.path().join("target.txt"),
            dir.path().join("src/link.rs"),
        )
        .unwrap();
        #[cfg(unix)]
        let plan = authorize_intents(dir.path(), &[write_intent("src/link.rs", "x")], &policy());
        #[cfg(unix)]
        {
            assert!(plan.effects.is_empty());
            assert_eq!(plan.dropped_count(), 1);
            assert!(plan.dropped[0].reason.contains("symbolic link"));
        }
    }

    #[test]
    fn write_with_missing_parent_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[write_intent("src/nested/x.rs", "x")],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("parent directory"));
    }

    #[test]
    fn tool_definitions_cover_exactly_the_allowed_set() {
        let tools = authoring_tool_definitions();
        let names: Vec<&str> = tools.iter().map(|tool| tool.name.as_str()).collect();
        assert_eq!(names, ALLOWED_TOOLS);
        // The advertised tool set is the authority: every advertised tool is
        // authorized and every authorized tool is advertised, so a tool the
        // broker would refuse can never be offered to the model.
        for tool in &tools {
            assert!(ALLOWED_TOOLS.contains(&tool.name.as_str()));
            assert!(tool.parameters.is_object());
        }
        for allowed in ALLOWED_TOOLS {
            assert!(names.contains(allowed));
        }
    }

    #[test]
    fn empty_intent_name_is_dropped() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[intent(
                "   ",
                serde_json::json!({ "destination": "src/x", "content": "y" }),
            )],
            &policy(),
        );
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 1);
    }

    #[test]
    fn plan_enforces_plan_bound_by_dropping_all() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let mut policy = policy();
        policy.max_plan_content_bytes = 3;
        // The two effects total four bytes, over the three-byte plan bound.
        let plan = authorize_intents(
            dir.path(),
            &[
                write_intent("src/a.rs", "ab"),
                write_intent("src/b.rs", "cd"),
            ],
            &policy,
        );
        // The plan-wide bound is enforced inside authorization itself: no
        // caller can ever observe an over-budget plan, applied or otherwise.
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 2);
        assert!(
            plan.dropped
                .iter()
                .all(|dropped| dropped.reason.contains("plan bound"))
        );
    }

    #[test]
    fn multiple_intents_partition_into_effects_and_drops() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join("tests")).unwrap();
        std::fs::write(dir.path().join("src/ex.rs"), "x").unwrap();
        let intents = vec![
            write_intent("src/ok.rs", "ok"),
            intent("mount", serde_json::json!({ "src": "x" })),
            edit_intent("src/ex.rs", "x", "y"),
            write_intent("../escape", "z"),
        ];
        let plan = authorize_intents(dir.path(), &intents, &policy());
        assert_eq!(plan.effects.len(), 2);
        assert_eq!(plan.dropped_count(), 2);
        let tools: Vec<&str> = plan.dropped.iter().map(|d| d.tool.as_str()).collect();
        assert!(tools.contains(&"mount"));
        assert!(tools.contains(&"write_file"));
    }

    fn propose_intent(summary: &str, why: &str) -> ToolIntent {
        intent(
            "propose_decision",
            serde_json::json!({
                "summary": summary,
                "why": why,
                "intent_reference": "CONTRACT.md#list-results",
                "alternatives": [
                    {"action":"Paginate the API","consequence":"Clients must handle pages."},
                    {"action":"Keep the API","consequence":"Revise the response size guarantee."}
                ],
                "recommendation": "Paginate to preserve the response size guarantee."
            }),
        )
    }

    fn dependency_intent(name: &str, origin: &str) -> ToolIntent {
        intent(
            "request_dependency",
            serde_json::json!({ "name": name, "origin": origin }),
        )
    }

    #[test]
    fn valid_propose_becomes_a_surfaced_decision() {
        let plan = authorize_intents(
            tempdir().unwrap().path(),
            &[propose_intent(
                "Choose a result size guarantee",
                "The existing contract leaves these guarantees in conflict.",
            )],
            &policy(),
        );
        assert!(plan.has_decision());
        assert_eq!(plan.decision_count(), 1);
        assert!(plan.effects.is_empty());
        assert_eq!(plan.dropped_count(), 0);
        assert_eq!(plan.decisions[0].summary, "Choose a result size guarantee");
        for detail in [
            "CONTRACT.md#list-results",
            "Clients must handle pages.",
            "## Recommendation",
        ] {
            assert!(plan.decisions[0].why.contains(detail));
        }
    }

    fn propose_intent_raw(args: serde_json::Value) -> ToolIntent {
        intent("propose_decision", args)
    }

    #[test]
    fn propose_with_a_patch_records_the_patch_only() {
        let mut call = propose_intent(
            "Choose the result size guarantee",
            "Neither choice is authorized.",
        );
        call.arguments["patch"] = serde_json::json!("s/old/new");
        let plan = authorize_intents(tempdir().unwrap().path(), &[call], &policy());
        assert_eq!(plan.decision_count(), 1);
        assert_eq!(plan.decisions[0].patch.as_deref(), Some("s/old/new"));
    }

    #[test]
    fn propose_without_a_patch_leaves_patch_none() {
        let plan = authorize_intents(
            tempdir().unwrap().path(),
            &[propose_intent(
                "Choose the result size guarantee",
                "Neither choice is authorized.",
            )],
            &policy(),
        );
        assert_eq!(plan.decision_count(), 1);
        assert!(plan.decisions[0].patch.is_none());
    }

    #[test]
    fn invalid_decisions_return_specific_failed_feedback() {
        let dir = tempdir().unwrap();
        let valid = propose_intent(
            "Choose the result size guarantee",
            "Neither choice is authorized.",
        );
        for (pointer, invalid, diagnostic) in [
            ("/summary", serde_json::Value::Null, "`summary`"),
            ("/why", serde_json::json!("  "), "`why`"),
            (
                "/intent_reference",
                serde_json::json!("../CONTRACT.md#list-results"),
                "local intent",
            ),
            (
                "/alternatives/0/consequence",
                serde_json::json!("  "),
                "`consequence`",
            ),
            (
                "/alternatives/1/action",
                serde_json::json!("paginate  THE API"),
                "distinct actions",
            ),
            (
                "/recommendation",
                serde_json::json!("a".repeat(MAX_DECISION_BYTES + 1)),
                "byte bound",
            ),
        ] {
            let mut call = valid.clone();
            *call.arguments.pointer_mut(pointer).unwrap() = invalid;
            let plan = authorize_intents(dir.path(), &[call], &policy());
            assert!(plan.decisions.is_empty());
            assert!(plan.dropped.is_empty());
            let [read] = &plan.reads[..] else {
                panic!("expected one failed tool result: {plan:?}");
            };
            assert_eq!(read.outcome, ReadOutcome::DecisionRevision);
            assert!(read.content.contains(diagnostic), "{}", read.content);
        }
    }

    #[test]
    fn malformed_decision_arguments_get_revision_feedback_without_a_decision() {
        let dir = tempdir().unwrap();
        let truncated = intent(
            "propose_decision",
            serde_json::json!({
                "_malformed_arguments_error": "EOF while parsing a string",
                "_malformed_arguments_preview": "{\"summary\":\"Choose"
            }),
        );
        let plan = authorize_intents(dir.path(), &[truncated], &policy());
        assert!(plan.decisions.is_empty(), "{plan:?}");
        assert!(
            plan.effects.is_empty() && plan.dropped.is_empty(),
            "{plan:?}"
        );
        let [read] = &plan.reads[..] else {
            panic!("expected one corrective tool result: {plan:?}");
        };
        assert_eq!(read.outcome, ReadOutcome::DecisionRevision);
        assert!(
            read.content.contains("malformed or truncated"),
            "{}",
            read.content
        );
        assert!(read.content.contains("No writes"), "{}", read.content);
        assert!(
            read.content.contains("`intent_reference`"),
            "{}",
            read.content
        );
        // A corrected resubmission then surfaces normally.
        let corrected = propose_intent(
            "Choose the result size guarantee",
            "Neither choice is authorized.",
        );
        let plan = authorize_intents(dir.path(), &[corrected], &policy());
        assert_eq!(plan.decision_count(), 1);
        assert!(plan.reads.is_empty());
    }

    #[test]
    fn exact_registry_revision_dependency_is_accepted() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let plan = authorize_intents(
            dir.path(),
            &[dependency_intent("serde", "1.0.200")],
            &policy(),
        );
        assert_eq!(plan.dependency_request_count(), 1);
        assert!(plan.decisions.is_empty());
        assert_eq!(plan.dependency_requests[0].name, "serde");
        assert_eq!(plan.dependency_requests[0].origin, "1.0.200");
    }

    #[test]
    fn wildcard_dependency_is_surfaced_as_a_decision() {
        let plan = authorize_intents(
            tempdir().unwrap().path(),
            &[dependency_intent("serde", "*")],
            &policy(),
        );
        assert!(plan.has_decision());
        assert_eq!(plan.decision_count(), 1);
        assert_eq!(plan.dependency_request_count(), 0);
    }

    #[test]
    fn loopback_dependency_origin_is_surfaced_as_a_decision() {
        let plan = authorize_intents(
            tempdir().unwrap().path(),
            &[dependency_intent(
                "local-crate",
                "git+https://127.0.0.1:8443/some/crate.git",
            )],
            &policy(),
        );
        assert_eq!(plan.decision_count(), 1);
        assert_eq!(plan.dependency_request_count(), 0);
    }

    #[test]
    fn rfc1918_private_ip_origins_are_surfaced_as_a_decision() {
        // The whole 172.16.0.0/12 block is private, not just 172.16.x and
        // 172.17.x. Each of these pinned VCS origins must be surfaced as a
        // decision rather than accepted as an in-policy dependency request.
        let private_origins = [
            "git+https://172.16.0.0/crate.git?rev=abcdef1",
            "git+https://172.17.0.5/crate.git?rev=abcdef1",
            "git+https://172.20.0.5/crate.git?rev=abcdef1",
            "git+https://172.31.255.255/crate.git?rev=abcdef1",
            "https://172.25.10.9/crate.git?rev=abcdef1",
        ];
        for origin in private_origins {
            let plan = authorize_intents(
                tempdir().unwrap().path(),
                &[dependency_intent("private-crate", origin)],
                &policy(),
            );
            assert_eq!(plan.decision_count(), 1, "origin {origin} must be surfaced");
            assert_eq!(
                plan.dependency_request_count(),
                0,
                "origin {origin} must not be accepted"
            );
        }
        // The address just outside the block is not private; with a pinned ref
        // it is an in-policy request.
        let public_origin = "git+https://172.32.0.1/crate.git?rev=abcdef1";
        let plan = authorize_intents(
            tempdir().unwrap().path(),
            &[dependency_intent("public-crate", public_origin)],
            &policy(),
        );
        assert_eq!(
            plan.decision_count(),
            0,
            "172.32.x is outside the RFC 1918 block"
        );
        assert_eq!(plan.dependency_request_count(), 1);
    }

    #[test]
    fn dependency_missing_name_is_dropped() {
        let plan = authorize_intents(
            tempdir().unwrap().path(),
            &[intent(
                "request_dependency",
                serde_json::json!({ "origin": "1.0.0" }),
            )],
            &policy(),
        );
        assert_eq!(plan.dropped_count(), 1);
    }

    #[test]
    fn dependency_missing_origin_is_dropped() {
        let plan = authorize_intents(
            tempdir().unwrap().path(),
            &[intent(
                "request_dependency",
                serde_json::json!({ "name": "serde" }),
            )],
            &policy(),
        );
        assert_eq!(plan.dropped_count(), 1);
    }

    #[test]
    fn decision_and_dependency_and_write_partition_into_their_outcomes() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        let intents = vec![
            write_intent("src/a.rs", "a"),
            propose_intent("change approach", "not covered"),
            dependency_intent("tokio", "1.38.0"),
            dependency_intent("bad", "*"),
            intent("mount", serde_json::json!({})),
        ];
        let plan = authorize_intents(dir.path(), &intents, &policy());
        assert_eq!(plan.effects.len(), 1);
        assert_eq!(plan.dependency_request_count(), 1);
        assert_eq!(plan.decision_count(), 2);
        assert_eq!(plan.dropped_count(), 1);
    }

    #[test]
    fn all_closed_tools_are_advertised_in_the_tool_definitions() {
        let names: Vec<String> = authoring_tool_definitions()
            .into_iter()
            .map(|tool| tool.name)
            .collect();
        assert!(names.contains(&"read_file".to_owned()));
        assert!(names.contains(&"list_files".to_owned()));
        assert!(names.contains(&"write_file".to_owned()));
        assert!(names.contains(&"edit_file".to_owned()));
        assert!(names.contains(&"propose_decision".to_owned()));
        assert!(names.contains(&"request_dependency".to_owned()));
    }

    #[test]
    fn read_file_and_list_files_inspect_component_and_exclude_protected_state_dirs() {
        let dir = tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::create_dir_all(dir.path().join(".kvist")).unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"galla\"\n",
        )
        .unwrap();
        std::fs::write(dir.path().join("src/lib.rs"), "pub mod cache;\n").unwrap();
        std::fs::write(dir.path().join(".kvist/secret"), "hidden").unwrap();

        let list = intent("list_files", serde_json::json!({}));
        let read_cargo = intent(
            "read_file",
            serde_json::json!({ "path": "Cargo.toml", "start_line": 1, "end_line": 10 }),
        );
        let read_secret = intent("read_file", serde_json::json!({ "path": ".kvist/secret" }));
        let plan = authorize_intents(dir.path(), &[list, read_cargo, read_secret], &policy());
        assert_eq!(plan.reads.len(), 2);
        assert!(plan.reads[0].content.contains("Cargo.toml"));
        assert!(plan.reads[0].content.contains("src/lib.rs"));
        assert!(!plan.reads[0].content.contains(".kvist"));
        assert!(plan.reads[1].content.contains("name = \"galla\""));
        assert_eq!(plan.dropped_count(), 1);
        assert!(plan.dropped[0].reason.contains("excluded directory"));
    }

    #[test]
    fn write_file_authorizes_an_eof_newline_change() {
        let dir = tempdir().unwrap();
        fs::create_dir(dir.path().join("src")).unwrap();
        fs::write(dir.path().join("src/lib.rs"), "fn main() {}").unwrap();
        let edit = write_intent("src/lib.rs", "fn main() {}\n");
        let plan = authorize_intents(dir.path(), std::slice::from_ref(&edit), &policy());
        assert_eq!(plan.effects.len(), 1);
        fs::write(dir.path().join("src/lib.rs"), "fn main() {}\n").unwrap();
        let plan = authorize_intents(dir.path(), &[edit], &policy());
        assert!(plan.effects.is_empty());
        assert_eq!(plan.reads[0].outcome, ReadOutcome::Advisory);
    }

    #[test]
    fn cargo_toml_write_or_edit_surfaces_a_decision_instead_of_dropping() {
        let dir = tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"galla\"\nversion = \"0.3.0\"\n",
        )
        .unwrap();

        let noop_cargo = write_intent(
            "Cargo.toml",
            "[package]\nname = \"galla\"\nversion = \"0.3.0\"\n",
        );
        let noop_plan = authorize_intents(dir.path(), &[noop_cargo], &policy());
        assert_eq!(noop_plan.decision_count(), 0);
        assert_eq!(noop_plan.reads.len(), 1);
        assert!(
            noop_plan.reads[0]
                .content
                .contains("already has that exact content")
        );

        let changed_cargo = write_intent(
            "Cargo.toml",
            "[package]\nname = \"galla\"\nversion = \"0.4.0\"\n",
        );
        let plan = authorize_intents(dir.path(), &[changed_cargo], &policy());
        assert_eq!(plan.decision_count(), 1);
        assert_eq!(plan.dropped_count(), 0);
        assert!(plan.effects.is_empty());
        assert!(plan.decisions[0].summary.contains("Cargo.toml"));
        let patch = plan.decisions[0].patch.as_deref().expect("diff patch");
        assert!(patch.contains("--- a/Cargo.toml"));
        assert!(patch.contains("-version = \"0.3.0\""));
        assert!(patch.contains("+version = \"0.4.0\""));

        std::fs::create_dir_all(dir.path().join("src")).unwrap();
        std::fs::write(dir.path().join("src/validation.rs"), "x".repeat(512)).unwrap();
        let stub_overwrite = write_intent("src/validation.rs", "fn stub() {}");
        let guard_plan = authorize_intents(dir.path(), &[stub_overwrite], &policy());
        assert!(guard_plan.effects.is_empty());
        assert_eq!(guard_plan.reads.len(), 1);
        assert!(
            guard_plan.reads[0]
                .content
                .contains("refused destructive overwrite")
        );

        let completion_turn = ModelTurn {
            text: "The tests have been successfully added.".into(),
            reasoning: None,
            tool_intents: vec![propose_intent_raw(serde_json::json!({
                "summary": "Cache promotion atomicity and checksum verification tests implemented",
                "why": "The task has been completed with comprehensive tests added to src/cache.rs.",
                "patch": "No additional manifest changes needed - tests use existing tempfile dependency"
            }))],
            finish_reason: sav::FinishReason::ToolCalls,
            provider: sav::LocalModelProvider::LlamaServer,
            model: "fixture".into(),
            response_id: None,
            provider_request_id: None,
            timings: None,
            usage: None,
        };
        let turn_plan = authorize_turn(dir.path(), &completion_turn, &policy());
        assert_eq!(turn_plan.decision_count(), 0);
        assert_eq!(turn_plan.reads.len(), 1);
        assert_eq!(turn_plan.reads[0].outcome, ReadOutcome::DecisionRevision);

        let internal_note_turn = ModelTurn {
            text: String::new(),
            reasoning: None,
            tool_intents: vec![propose_intent_raw(serde_json::json!({
                "summary": "Need to verify public API exports in src/cache.rs for test file",
                "why": "The test file I created uses types like PromotionPlan, promote, inspect_source which need to be publicly exported from the cache module. I need to check if these are pub or if I need to add pub exports.",
                "patch": "// Check src/cache.rs for pub exports of:\n// - PromotionPlan\n// - promote function"
            }))],
            finish_reason: sav::FinishReason::ToolCalls,
            provider: sav::LocalModelProvider::LlamaServer,
            model: "fixture".into(),
            response_id: None,
            provider_request_id: None,
            timings: None,
            usage: None,
        };
        let internal_plan = authorize_turn(dir.path(), &internal_note_turn, &policy());
        assert_eq!(internal_plan.decision_count(), 0);
        assert_eq!(internal_plan.reads.len(), 1);
        assert_eq!(
            internal_plan.reads[0].outcome,
            ReadOutcome::DecisionRevision
        );

        std::fs::write(
            dir.path().join("src/cache.rs"),
            "pub struct Staging;\n\npub fn promote() {}\n",
        )
        .unwrap();
        let dup_edit = edit_intent(
            "src/cache.rs",
            "pub struct Staging;",
            "pub struct Staging;\npub fn promote() {}",
        );
        let dup_plan = authorize_intents(dir.path(), &[dup_edit], &policy());
        assert!(dup_plan.effects.is_empty());
        assert_eq!(dup_plan.dropped.len(), 1);
        assert!(dup_plan.dropped[0].reason.contains("ALREADY defined"));

        let search_read = intent(
            "read_file",
            serde_json::json!({ "path": "src/cache.rs", "search": "fn promote" }),
        );
        let search_plan = authorize_intents(dir.path(), &[search_read], &policy());
        assert_eq!(search_plan.reads.len(), 1);
        assert!(search_plan.reads[0].content.contains("found 1 match(es)"));

        let malformed_arg_call = intent(
            "edit_file",
            serde_json::json!({
                "_malformed_arguments_error": "EOF while parsing a string",
                "_malformed_arguments_preview": "{\"destination\":\"src/cache.rs\""
            }),
        );
        let malformed_plan = authorize_intents(dir.path(), &[malformed_arg_call], &policy());
        assert_eq!(malformed_plan.dropped_count(), 0);
        assert_eq!(malformed_plan.reads.len(), 1);
        assert_eq!(malformed_plan.reads[0].path, "malformed-tool-arguments");
    }
}
