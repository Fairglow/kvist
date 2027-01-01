//! Batched triage of blocked tasks: deterministic fail-fast first,
//! one architect assessment per failure cluster, never per task.
//!
//! A blocked task is a failure, not a decision. The
//! `awaiting-decision` path (`decisions::auto_prepare`) assesses
//! every pause, because a pause means "something worth assessing".
//! A blocked task has already spent its repair rounds; an
//! assessment that re-reads the same diagnostics would mostly
//! re-derive "still failing". So blocked tasks are handled in
//! two stages:
//!
//! 1. **Fail-fast (deterministic, no model).** Every blocked task
//!    gets a stable signature derived from its retained
//!    `blocked_reason`: the failing command, the sorted failing
//!    case names, or a diagnostic class. Signatures that are
//!    self-describing — environment failures, missing named
//!    cases, missing inputs, intent gaps — are recorded and left
//!    blocked; the next run fails fast on the same signature
//!    instead of re-diagnosing.
//! 2. **Cluster assessment (one architect call per signature).**
//!    Only when a signature is shared by at least two blocked
//!    tasks, or a component pass drains with blocked tasks
//!    remaining, the architect assesses the cluster once:
//!    `actionable-guidance` (a lever repair did not try) reopens
//!    the cluster's tasks to `pending` with consume-once
//!    guidance; `environment`, `missing-input`, `intent`,
//!    `human`, and `no-action` leave the tasks blocked, with the
//!    verdict recorded so unchanged evidence is never
//!    re-assessed.
//!
//! Triage never generates decision options, never applies a
//! plan, never edits intent, and never re-dispatches a task.
//! Review phases are triage-only: they are never auto-reopened.
//! The sweep is best-effort and runs only after the operation
//! lock drops; a failure leaves blocked tasks untouched.

use std::collections::BTreeMap;

use super::decisions::review_storage;
use super::*;
use crate::task_queue::current_phases;

/// Directory under `.kvist` holding triage records.
const TRIAGE_DIRECTORY: &str = ".kvist/triage";
/// Maximum number of clusters assessed in one sweep. The sweep
/// is a janitor, not a second run: bound the model work so a
/// badly-blocked component cannot stall the next pass.
const MAX_CLUSTERS_PER_SWEEP: usize = 4;
/// Maximum number of tasks whose evidence is quoted in one
/// cluster assessment brief.
const MAX_CLUSTER_EVIDENCE: usize = 4;
/// Bound on the first diagnostic excerpt carried in a brief.
const MAX_EXCERPT_BYTES: usize = 2048;
/// Bound on an architect verdict reason / guidance.
const MAX_VERDICT_BYTES: usize = 8192;

/// Diagnostic class derived deterministically from a retained
/// `blocked_reason`. The class decides whether the failure is
/// self-describing (fail fast, no model) or needs a cluster
/// assessment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum FailureClass {
    /// Infrastructure: sandbox, vendoring, toolchain, timeout.
    /// No edit fixes it.
    Environment,
    /// A named external case is missing from the registered
    /// suite; restoring it is a suite fix, not task work.
    MissingNamedCase,
    /// Approved inputs were not supplied; names the gap.
    MissingInput,
    /// The failure implicates an intent document.
    Intent,
    /// A verification failure (test/clippy/build) whose repair
    /// rounds are spent. Needs a cluster to be worth assessing.
    Verification,
    /// Anything else with a recorded reason.
    Other,
}

impl FailureClass {
    fn name(self) -> &'static str {
        match self {
            Self::Environment => "environment",
            Self::MissingNamedCase => "missing-named-case",
            Self::MissingInput => "missing-input",
            Self::Intent => "intent",
            Self::Verification => "verification",
            Self::Other => "other",
        }
    }

    /// Self-describing classes fail fast without a model call.
    fn fail_fast(self) -> bool {
        matches!(
            self,
            Self::Environment | Self::MissingNamedCase | Self::MissingInput | Self::Intent
        )
    }
}

/// Kebab-case name for a task kind, for signatures and briefs.
fn kind_name(kind: TaskKind) -> &'static str {
    match kind {
        TaskKind::Test => "test",
        TaskKind::Implementation => "implementation",
        TaskKind::ContractTest => "contract-test",
        TaskKind::SourceReview => "source-review",
        TaskKind::SecurityAudit => "security-audit",
        TaskKind::ComplianceReview => "compliance-review",
    }
}

/// Classify a retained blocked reason. Deterministic and
/// conservative: an unrecognised reason is `Other`, which only
/// becomes assessable as part of a cluster.
fn classify_reason(reason: &str) -> FailureClass {
    let lower = reason.to_ascii_lowercase();
    if lower.contains("sandbox runner")
        || lower.contains("sandbox error")
        || lower.contains("egress is forbidden")
        || lower.contains("offline vendoring is not available")
        || lower.contains("no such file or directory")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("nested")
        || lower.contains("galla cannot fetch")
        || lower.contains("rustup")
        || lower.contains("toolchain")
    {
        return FailureClass::Environment;
    }
    if lower.contains("no complete rust case")
        || lower.contains("no complete case")
        || lower.contains("registered external suite")
        || lower.contains("restore the named case")
    {
        return FailureClass::MissingNamedCase;
    }
    if lower.contains("missing input")
        || lower.contains("missing approved inputs")
        || lower.contains("was not supplied")
        || lower.contains("was not in the project snapshot")
    {
        return FailureClass::MissingInput;
    }
    if lower.contains("requirements.md")
        || lower.contains("contract.md")
        || lower.contains("design.md")
        || lower.contains("root_contract.md")
    {
        return FailureClass::Intent;
    }
    if lower.contains("verification failed")
        || lower.contains("test-command verification failed")
        || lower.contains("cargo test")
        || lower.contains("cargo clippy")
        || lower.contains("cargo build")
    {
        return FailureClass::Verification;
    }
    FailureClass::Other
}

/// The failing test/clippy case names a blocked reason names,
/// sorted and de-duplicated. These are the shared-cause
/// fingerprint: two tasks failing the same case share a cause
/// even when their commands differ.
fn failing_cases(reason: &str) -> Vec<String> {
    let mut cases: Vec<String> = reason
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            line.strip_prefix("- ")
                .and_then(|rest| rest.split_whitespace().next())
                .filter(|name| {
                    !name.is_empty()
                        && name.len() < 256
                        && name.chars().all(|ch| {
                            ch.is_ascii_alphanumeric() || matches!(ch, '_' | '-' | '.' | ':')
                        })
                        && (name.contains("::") || name.contains('_'))
                })
                .map(str::to_owned)
        })
        .collect();
    cases.sort();
    cases.dedup();
    cases
}

/// The failing command a blocked reason names, if any.
fn failing_command(reason: &str) -> Option<String> {
    for line in reason.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Command: '") {
            return Some(rest.trim_end_matches('\'').to_owned());
        }
        if let Some(rest) = trimmed.strip_prefix("Command: ") {
            return Some(rest.trim_end_matches('\'').to_owned());
        }
        if let Some(rest) = trimmed.strip_prefix("Latest failed check: `") {
            return Some(rest.trim_end_matches('`').to_owned());
        }
    }
    None
}

/// A stable, content-addressed signature for one blocked task.
/// Tasks sharing a signature share a cause: the same failing
/// case, or the same diagnostic class when no case is named.
fn failure_signature(task: &Task) -> String {
    let reason = task.blocked_reason.as_deref().unwrap_or("");
    let class = classify_reason(reason);
    let mut key = format!("{}:{}", kind_name(task.kind), class.name());
    let cases = failing_cases(reason);
    if !cases.is_empty() {
        key.push(':');
        key.push_str(&cases.join(","));
    } else if let Some(command) = failing_command(reason) {
        key.push(':');
        key.push_str(&command);
    } else {
        // No case and no command: fall back to the first
        // non-empty diagnostic line, so identical unlocated
        // failures still cluster.
        key.push(':');
        key.push_str(
            reason
                .lines()
                .map(str::trim)
                .find(|line| !line.is_empty())
                .unwrap_or(""),
        );
    }
    digest(key.as_bytes())
}

/// First diagnostic excerpt for a brief, bounded and trimmed.
fn excerpt(reason: &str) -> String {
    let mut text = String::new();
    for line in reason.lines() {
        if text.len() >= MAX_EXCERPT_BYTES {
            break;
        }
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(line.trim());
    }
    text.chars().take(MAX_EXCERPT_BYTES).collect()
}

/// Group blocked tasks by signature. A group is assessable
/// when its signature is shared by at least two tasks, or the
/// pass drained (the caller passes `drained`).
fn clusters<'a>(tasks: &[&'a Task], drained: bool) -> Vec<Vec<&'a Task>> {
    let mut grouped: BTreeMap<String, Vec<&'a Task>> = BTreeMap::new();
    for task in tasks {
        grouped
            .entry(failure_signature(task))
            .or_default()
            .push(task);
    }
    grouped
        .into_values()
        .filter(|group| drained || group.len() >= 2)
        .collect()
}

/// The architect's verdict on one cluster.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum TriageVerdict {
    /// A lever repair did not try; reopen with guidance.
    ActionableGuidance,
    /// Infrastructure prerequisite; leave blocked.
    Environment,
    /// A named external case is missing; leave blocked.
    MissingNamedCase,
    /// Approved inputs missing; leave blocked.
    MissingInput,
    /// Intent must change; leave blocked for a component task.
    Intent,
    /// Only the human can settle it; leave blocked.
    Human,
    /// Nothing useful to do; leave blocked.
    NoAction,
}

/// Signed, once-per-signature triage record.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct TriageRecord {
    schema_version: u32,
    signature: String,
    component: String,
    class: String,
    task_ids: Vec<String>,
    verdict: TriageVerdict,
    reason: String,
    guidance: String,
    #[serde(default)]
    applied: bool,
    authentication_tag: String,
}

fn triage_tag(record: &TriageRecord, secret: &[u8]) -> String {
    hmac_sha256(
        secret,
        format!(
            "blocked-triage-v1\n{}\n{}\n{}\n{:?}\n{}\n{}\n{}\n{}",
            record.signature,
            record.component,
            record.class,
            record.verdict,
            record.reason,
            record.guidance,
            record.task_ids.join(","),
            record.applied
        )
        .as_bytes(),
    )
}

/// Sweep blocked tasks after a run's lock drops. Best-effort:
/// a failure for one cluster is reported and never fails the
/// run that produced the block. Fail-fast classes are recorded
/// without a model call. A pass is considered drained when no
/// dependency-ready pending work remains, which is when a
/// singleton blocked cluster is worth assessing. Returns
/// operator notes.
pub(super) fn auto_triage(project_dir: &Path, component: &Path) -> Result<Vec<String>> {
    let context = context_for(project_dir, component)?;
    let queue = read_queue(&context.component_dir)?;
    let blocked: Vec<&Task> = current_phases(&queue.tasks)
        .into_iter()
        .filter(|task| task.status == TaskStatus::Blocked && task.recovery_state.is_none())
        .collect();
    if blocked.is_empty() {
        return Ok(Vec::new());
    }
    let drained = crate::task_queue::ready_task_ids(&queue.tasks).is_empty();
    let mut notes = Vec::new();
    let groups = clusters(&blocked, drained);
    let mut assessed = 0usize;
    for group in &groups {
        if assessed >= MAX_CLUSTERS_PER_SWEEP {
            break;
        }
        let signature = failure_signature(group[0]);
        let class = classify_reason(group[0].blocked_reason.as_deref().unwrap_or(""));
        if class.fail_fast() {
            // Self-describing: record once, leave blocked.
            match record_fail_fast(&context, &signature, class, group) {
                Ok(Some(note)) => notes.push(note),
                Ok(None) => {}
                Err(error) => notes.push(format!(
                    "triage for `{}` failed ({error}); task left blocked",
                    group[0].public_id()
                )),
            }
            continue;
        }
        assessed += 1;
        match triage_cluster(&context, &signature, class, group) {
            Ok(note) => notes.push(note),
            Err(error) => notes.push(format!(
                "triage for blocked cluster `{}` failed ({error}); tasks left blocked",
                signature
            )),
        }
    }
    Ok(notes)
}

/// Record a fail-fast signature without a model call, once per
/// signature. Returns a note only when newly recorded.
fn record_fail_fast(
    context: &TaskContext,
    signature: &str,
    class: FailureClass,
    group: &[&Task],
) -> Result<Option<String>> {
    let path = triage_path(context, signature);
    if read_optional(&path)?.is_some() {
        return Ok(None);
    }
    let record = TriageRecord {
        schema_version: 1,
        signature: signature.to_owned(),
        component: context.component_path.display().to_string(),
        class: class.name().to_owned(),
        task_ids: group.iter().map(|task| task.id.clone()).collect(),
        verdict: match class {
            FailureClass::Environment => TriageVerdict::Environment,
            FailureClass::MissingNamedCase => TriageVerdict::MissingNamedCase,
            FailureClass::MissingInput => TriageVerdict::MissingInput,
            FailureClass::Intent => TriageVerdict::Intent,
            _ => TriageVerdict::NoAction,
        },
        reason: format!(
            "fail-fast: {} signature is self-describing; no assessment spent",
            class.name()
        ),
        guidance: String::new(),
        applied: true,
        authentication_tag: String::new(),
    };
    let mut record = record;
    record.authentication_tag = triage_tag(&record, &review_storage::secret(context)?);
    let text =
        serde_json::to_string_pretty(&record).map_err(|error| KvistError::AgentEvidenceFailed {
            reason: format!("triage record: {error}"),
        })?;
    write_new_if_absent(context, &path, &text)?;
    Ok(Some(format!(
        "blocked cluster `{}` ({}) recorded as {}: left blocked; no assessment spent",
        signature,
        class.name(),
        group
            .iter()
            .map(|task| task.public_id())
            .collect::<Vec<_>>()
            .join(", ")
    )))
}

/// Assess one cluster with the architect, once per signature.
/// A stored, authenticated record is reused; an applied record
/// is returned without re-issuing guidance.
fn triage_cluster(
    context: &TaskContext,
    signature: &str,
    class: FailureClass,
    group: &[&Task],
) -> Result<String> {
    let path = triage_path(context, signature);
    if let Some(text) = read_optional(&path)? {
        let stored: TriageRecord =
            serde_json::from_str(&text).map_err(|error| KvistError::AgentEvidenceFailed {
                reason: format!("stored triage record does not parse: {error}"),
            })?;
        if stored.signature == signature
            && stored.authentication_tag == triage_tag(&stored, &review_storage::secret(context)?)
        {
            return Ok(format!(
                "blocked cluster `{}` already triaged ({:?}); tasks left as recorded",
                signature, stored.verdict
            ));
        }
        return Err(KvistError::AgentEvidenceFailed {
            reason: "stored triage record does not authenticate".into(),
        });
    }
    let brief = serde_json::json!({
        "schema_version": 1,
        "phase": "blocked-triage",
        "signature": signature,
        "class": class.name(),
        "tasks": group.iter().take(MAX_CLUSTER_EVIDENCE).map(|task| serde_json::json!({
            "task_id": task.id,
            "public_id": task.public_id(),
            "kind": kind_name(task.kind),
            "title": task.title,
            "requirements": task.requirements,
            "diagnostic": excerpt(task.blocked_reason.as_deref().unwrap_or("")),
        })).collect::<Vec<_>>(),
        "human_request": "Assess this blocked-task cluster. Repair rounds are already spent. Name a lever repair did not try, or say so. Do not apply anything; return exactly one verdict: actionable-guidance (with bounded guidance), environment, missing-named-case, missing-input, intent, human, or no-action.",
    });
    let mut files = BTreeMap::new();
    files.insert(
        "CLUSTER.json".to_owned(),
        serde_json::to_string_pretty(&brief).map_err(|error| KvistError::AgentEvidenceFailed {
            reason: format!("triage brief: {error}"),
        })?,
    );
    let (report, _operations) =
        super::decisions::ask_architect(context, &group[0].id, "blocked-triage", brief, files)?;
    let parsed: serde_json::Value =
        serde_json::from_str(&report).map_err(|error| KvistError::AgentEvidenceFailed {
            reason: format!("triage verdict is not valid JSON: {error}"),
        })?;
    let verdict = match parsed.get("verdict").and_then(serde_json::Value::as_str) {
        Some("actionable-guidance") => TriageVerdict::ActionableGuidance,
        Some("environment") => TriageVerdict::Environment,
        Some("missing-named-case") => TriageVerdict::MissingNamedCase,
        Some("missing-input") => TriageVerdict::MissingInput,
        Some("intent") => TriageVerdict::Intent,
        Some("human") => TriageVerdict::Human,
        Some("no-action") => TriageVerdict::NoAction,
        _ => {
            return Err(KvistError::AgentEvidenceFailed {
                reason: "triage verdict is not actionable-guidance, environment, missing-named-case, missing-input, intent, human, or no-action".into(),
            });
        }
    };
    let reason = parsed
        .get("reason")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    let guidance = parsed
        .get("guidance")
        .and_then(serde_json::Value::as_str)
        .unwrap_or("")
        .to_owned();
    if reason.trim().is_empty() || reason.len() > MAX_VERDICT_BYTES {
        return Err(KvistError::AgentEvidenceFailed {
            reason: "triage reason must be meaningful and bounded".into(),
        });
    }
    if verdict == TriageVerdict::ActionableGuidance
        && (guidance.trim().is_empty() || guidance.len() > MAX_VERDICT_BYTES)
    {
        return Err(KvistError::AgentEvidenceFailed {
            reason: "actionable-guidance verdict requires bounded guidance".into(),
        });
    }
    if verdict != TriageVerdict::ActionableGuidance && !guidance.is_empty() {
        return Err(KvistError::AgentEvidenceFailed {
            reason: "only an actionable-guidance verdict may carry guidance".into(),
        });
    }
    let mut record = TriageRecord {
        schema_version: 1,
        signature: signature.to_owned(),
        component: context.component_path.display().to_string(),
        class: class.name().to_owned(),
        task_ids: group.iter().map(|task| task.id.clone()).collect(),
        verdict,
        reason,
        guidance,
        applied: false,
        authentication_tag: String::new(),
    };
    record.authentication_tag = triage_tag(&record, &review_storage::secret(context)?);
    let text =
        serde_json::to_string_pretty(&record).map_err(|error| KvistError::AgentEvidenceFailed {
            reason: format!("triage record: {error}"),
        })?;
    write_new_if_absent(context, &path, &text)?;
    if verdict == TriageVerdict::ActionableGuidance {
        apply_actionable_guidance(context, &record, group)?;
        return Ok(format!(
            "blocked cluster `{}` triaged as actionable-guidance; {} reopened to pending with guidance",
            signature,
            group
                .iter()
                .map(|task| task.public_id())
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if verdict == TriageVerdict::Human {
        // A judgment-shaped block is a decision, not a failure:
        // move the cluster to awaiting-decision so options are
        // generated and a human rules, instead of leaving the task
        // blocked with a verdict nobody can act on. Review phases
        // stay blocked: they are triage-only and never reopened.
        let mut moved = Vec::new();
        for task in group {
            if task.kind.is_review() {
                continue;
            }
            transition_task_status(
                context,
                task,
                TaskStatus::AwaitingDecision,
                Some(&record.reason),
            )?;
            moved.push(task.public_id().to_owned());
        }
        mark_applied(context, &record)?;
        if moved.is_empty() {
            return Ok(format!(
                "blocked cluster `{}` triaged as human: review phases left blocked ({})",
                signature, record.reason
            ));
        }
        return Ok(format!(
            "blocked cluster `{}` triaged as human: {} moved to awaiting-decision ({})",
            signature,
            moved.join(", "),
            record.reason
        ));
    }
    // Non-actionable verdicts are applied (recorded) so the
    // same signature is never re-assessed.
    mark_applied(context, &record)?;
    Ok(format!(
        "blocked cluster `{}` triaged as {:?}: left blocked ({})",
        signature, verdict, record.reason
    ))
}

/// Reopen a cluster's tasks with consume-once guidance. The
/// guidance is written under `.kvist/decisions/` in the same
/// shape `decisions::apply_remediation` writes, so
/// `refinement::take_remediation_guidance` delivers it once on
/// the next dispatch. Review phases are never reopened.
fn apply_actionable_guidance(
    context: &TaskContext,
    record: &TriageRecord,
    group: &[&Task],
) -> Result<()> {
    for task in group {
        if task.kind.is_review() {
            continue;
        }
        let guidance_path = context
            .component_dir
            .join(".kvist/decisions")
            .join(format!("{}-{}.guidance.json", record.signature, task.id));
        let guidance_record = serde_json::json!({
            "schema_version": 1,
            "capture": format!("{}-{}", record.signature, task.id),
            "task_id": task.id,
            "guidance": record.guidance,
            "reason": record.reason,
        });
        let text = serde_json::to_string_pretty(&guidance_record).map_err(|error| {
            KvistError::AgentEvidenceFailed {
                reason: format!("triage guidance: {error}"),
            }
        })?;
        match std::fs::symlink_metadata(&guidance_path) {
            Ok(_) => {
                if std::fs::read_to_string(&guidance_path).ok().as_deref() != Some(text.as_str()) {
                    return Err(KvistError::AgentEvidenceFailed {
                        reason: "triage guidance for this signature changed".into(),
                    });
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                write_new_file_atomically(&guidance_path, &text)?;
            }
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect triage guidance",
                    path: guidance_path.clone(),
                    source,
                });
            }
        }
        transition_task_status(context, task, TaskStatus::Pending, None)?;
    }
    mark_applied(context, record)
}

/// Mark a triage record applied, re-tagging it.
fn mark_applied(context: &TaskContext, record: &TriageRecord) -> Result<()> {
    let path = triage_path(context, &record.signature);
    let mut applied = record.clone();
    applied.applied = true;
    applied.authentication_tag = triage_tag(&applied, &review_storage::secret(context)?);
    let text = serde_json::to_string_pretty(&applied).map_err(|error| {
        KvistError::AgentEvidenceFailed {
            reason: format!("triage record: {error}"),
        }
    })?;
    let lock = TaskLock::for_context(
        context,
        "blocked-triage",
        &Timestamp::now().map_err(|source| KvistError::TaskClock { source })?,
    )?;
    let result = (|| {
        lock.revalidate()?;
        replace_file_atomically(&path, &text)
    })();
    let released = lock.release();
    result?;
    released
}

/// Transition one task under a fresh lock (never while a run
/// holds the lock).
fn transition_task_status(
    context: &TaskContext,
    task: &Task,
    target: TaskStatus,
    reason: Option<&str>,
) -> Result<()> {
    let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let lock = TaskLock::for_context(context, task.id.as_str(), &at)?;
    let result = transition_locked(context, &lock, &task.id, target, reason, &at, None);
    let released = lock.release();
    result?;
    released
}

fn triage_path(context: &TaskContext, signature: &str) -> std::path::PathBuf {
    context
        .component_dir
        .join(TRIAGE_DIRECTORY)
        .join(format!("{signature}.json"))
}

/// Read a triage record if present, bounding the read.
fn read_optional(path: &std::path::Path) -> Result<Option<String>> {
    match std::fs::symlink_metadata(path) {
        Ok(_) => Ok(Some(std::fs::read_to_string(path).map_err(|source| {
            KvistError::Io {
                operation: "inspect triage record",
                path: path.to_path_buf(),
                source,
            }
        })?)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(KvistError::Io {
            operation: "inspect triage record",
            path: path.to_path_buf(),
            source,
        }),
    }
}

/// Write a record only if no record exists yet; a second write
/// for the same signature must be byte-identical.
fn write_new_if_absent(context: &TaskContext, path: &std::path::Path, text: &str) -> Result<()> {
    let lock = TaskLock::for_context(
        context,
        "blocked-triage",
        &Timestamp::now().map_err(|source| KvistError::TaskClock { source })?,
    )?;
    let result = (|| {
        lock.revalidate()?;
        match std::fs::symlink_metadata(path) {
            Ok(_) => {
                if std::fs::read_to_string(path).ok().as_deref() != Some(text) {
                    return Err(KvistError::AgentEvidenceFailed {
                        reason: "triage record for this signature changed".into(),
                    });
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                if let Some(parent) = path.parent() {
                    std::fs::create_dir_all(parent).map_err(|source| KvistError::Io {
                        operation: "create triage directory",
                        path: parent.to_path_buf(),
                        source,
                    })?;
                }
                write_new_file_atomically(path, text)?;
            }
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect triage record",
                    path: path.to_path_buf(),
                    source,
                });
            }
        }
        Ok(())
    })();
    let released = lock.release();
    result?;
    released
}

/// Build a `TaskContext` from project/component paths, mirroring
/// the decision engine's context construction.
fn context_for(project_dir: &Path, component: &Path) -> Result<TaskContext> {
    let project_dir = project_dir
        .canonicalize()
        .map_err(|source| KvistError::Io {
            operation: "resolve project directory",
            path: project_dir.to_path_buf(),
            source,
        })?;
    let config = crate::config::load(&project_dir)?;
    let component_path = crate::context::normalize_component_path(component)?;
    Ok(TaskContext {
        project_dir: project_dir.clone(),
        component_path: component_path.clone(),
        component_dir: project_dir
            .join(&config.component_root)
            .join(&component_path),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_queue::TaskTimestamps;

    fn task(id: &str, reason: &str) -> Task {
        Task {
            id: id.to_owned(),
            item: None,
            title: "t".into(),
            description: "d".into(),
            context: "c".into(),
            purpose: "p".into(),
            expected_outcome: "o".into(),
            regression_tests: Vec::new(),
            required_read_paths: Vec::new(),
            kind: TaskKind::Implementation,
            status: TaskStatus::Blocked,
            depends_on: Vec::new(),
            requirements: Vec::new(),
            timestamps: TaskTimestamps {
                created_at: Timestamp::now().unwrap(),
                updated_at: Timestamp::now().unwrap(),
                completed_at: None,
                recovered: false,
            },
            blocked_reason: Some(reason.to_owned()),
            recovery_state: None,
            acceptance_id: None,
            disposition: None,
        }
    }

    #[test]
    fn same_failing_case_clusters_across_commands() {
        let a = task(
            "a",
            "test-command verification failed. Command: 'cargo test --offline --locked --lib --bins --package kvist-maerg', Exit code: Some(101). --- Stdout: Failing libtest cases (1 observed):\n- status::tests::task_value_names_the_component_locator_not_the_absolute_directory panicked",
        );
        let b = task(
            "b",
            "test-command verification failed. Command: 'cargo test --offline --locked --workspace', Exit code: Some(101). --- Stdout: Failing libtest cases (1 observed):\n- status::tests::task_value_names_the_component_locator_not_the_absolute_directory panicked",
        );
        assert_eq!(failure_signature(&a), failure_signature(&b));
        assert_eq!(
            classify_reason(&a.blocked_reason.clone().unwrap()),
            FailureClass::Verification
        );
    }

    #[test]
    fn different_cases_do_not_cluster() {
        let a = task(
            "a",
            "Failing libtest cases (1 observed):\n- foo::bar panicked",
        );
        let b = task(
            "b",
            "Failing libtest cases (1 observed):\n- baz::qux panicked",
        );
        assert_ne!(failure_signature(&a), failure_signature(&b));
    }

    #[test]
    fn environment_failures_fail_fast() {
        let reason = "sandbox runner `/home/stefan/.kvist/bin/galla` preparation or execution failed: sandbox error in inspect Rust resource ancestor `/home/stefan/.rustup/toolchains/1.83.0-x86_64-unknown-linux-gnu/bin/cargo`: No such file or directory (os error 2)";
        assert_eq!(classify_reason(reason), FailureClass::Environment);
        assert!(classify_reason(reason).fail_fast());
    }

    #[test]
    fn missing_named_case_fail_fast() {
        let reason = "verification hold: no complete Rust case `contract_verification_syntax_recovery` was found in the registered external suite; restore the named case and retry";
        assert_eq!(classify_reason(reason), FailureClass::MissingNamedCase);
        assert!(classify_reason(reason).fail_fast());
    }

    #[test]
    fn missing_input_fail_fast() {
        let reason = "missing input: Missing approved inputs for automatic-quality-repair-contract-tests (attempt-0026): STALLED_TASK.json was not in the project snapshot; the maerg/TODOS.yaml entry for this task was not supplied";
        assert_eq!(classify_reason(reason), FailureClass::MissingInput);
    }

    #[test]
    fn verification_only_assessable_when_shared_or_drained() {
        let a = task(
            "a",
            "Failing libtest cases (1 observed):\n- foo::bar panicked",
        );
        let b = task(
            "b",
            "Failing libtest cases (1 observed):\n- foo::bar panicked",
        );
        let tasks: Vec<&Task> = vec![&a, &b];
        assert_eq!(clusters(&tasks, false).len(), 1);
        let single: Vec<&Task> = vec![&a];
        assert!(clusters(&single, false).is_empty());
        assert_eq!(clusters(&single, true).len(), 1);
    }

    #[test]
    fn excerpt_is_bounded() {
        let reason = "x".repeat(5000);
        assert!(excerpt(&reason).len() <= MAX_EXCERPT_BYTES);
    }
}
