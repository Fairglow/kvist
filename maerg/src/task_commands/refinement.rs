//! A clean authoring stall is a handoff, not a new source of task authority.

use super::*;
use decisions::review_storage as store;

const MAX_FIELD_BYTES: usize = 2048;
const MAX_STEPS: usize = 6;

#[derive(Deserialize, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case", deny_unknown_fields)]
enum Advice {
    Plan { steps: Vec<Step> },
    NeedsInput { reason: String },
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Step {
    change: String,
    example: String,
    check: String,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct HeldInput {
    reason: String,
    signature: String,
}

/// A durable record that the developer asked for an input that does not
/// exist yet (a missing producer API or fixture), as opposed to a
/// generic stall. The first such deferral is recorded once; a later
/// dispatch on the same evidence fails fast with the recorded gap and
/// tells the operator to supply the input or schedule a producer,
/// instead of re-running the developer and the architect on unchanged
/// evidence.
#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct ProducerGap {
    need: String,
    checked: String,
    unblocks: String,
    signature: String,
}

fn producer_gap_from_reason(reason: &str) -> Option<(String, String, String)> {
    // The blocked_information failure carries the request in a stable
    // shape: "Need: …\n\nChecked: …\n\nUnblocks: …".
    let need = reason
        .split("Need: ")
        .nth(1)?
        .split("\n\nChecked: ")
        .next()?
        .trim()
        .to_owned();
    let checked = reason
        .split("\n\nChecked: ")
        .nth(1)?
        .split("\n\nUnblocks: ")
        .next()?
        .trim()
        .to_owned();
    let unblocks = reason
        .split("\n\nUnblocks: ")
        .nth(1)?
        .split("\n\nProvide the answer")
        .next()?
        .trim()
        .to_owned();
    (!need.is_empty() && !checked.is_empty()).then_some((need, checked, unblocks))
}

pub(super) struct Handoff {
    key: String,
    pub(super) guidance: Option<String>,
}

impl Handoff {
    pub(super) fn token(&self, phase: &str, attempt: &str, reason: &str) -> String {
        self.sign(phase, attempt, reason, self.guidance.as_deref())
    }

    fn sign(&self, phase: &str, attempt: &str, reason: &str, previous: Option<&str>) -> String {
        let domain = if phase == "verification-repair" {
            "verification-repair\n"
        } else {
            ""
        };
        hmac_sha256(
            self.key.as_bytes(),
            format!(
                "{domain}{attempt}\n{}\n{reason}",
                previous.map_or_else(String::new, |guidance| digest(guidance.as_bytes()))
            )
            .as_bytes(),
        )
    }
}

fn state(
    context: &TaskContext,
    queue: &TaskQueue,
    task: &Task,
    policy: &str,
    secret: &[u8],
) -> Result<(Handoff, String)> {
    let root = decisions::bounded_read(&context.project_dir.join("ROOT_CONTRACT.md"))?;
    let definition = serde_json::to_vec(&(
        "architect-handoff-v1",
        &context.component_path,
        &task.id,
        &task.item,
        (
            &task.title,
            &task.description,
            &task.context,
            &task.purpose,
            &task.expected_outcome,
        ),
        task.kind,
        (
            &task.depends_on,
            &task.requirements,
            &task.regression_tests,
            &task.required_read_paths,
        ),
        (
            &queue.component.requirements_revision,
            &queue.component.contract_revision,
            &queue.component.design_revision,
            &queue.component.parent_contract,
            digest(root.as_bytes()),
            policy,
        ),
    ))
    .map_err(|error| evidence_error(format!("serialize handoff identity: {error}")))?;
    Ok((
        Handoff {
            key: hmac_sha256(secret, &definition),
            guidance: None,
        },
        root,
    ))
}

struct Referral<'a> {
    attempt: &'a str,
    reason: &'a str,
    previous: Option<&'a str>,
    verification_failure: bool,
}

fn referral<'a>(handoff: &Handoff, events: &'a [Value]) -> Option<Referral<'a>> {
    let transition = events.last()?;
    if transition["phase"] != "committed"
        || transition["from_status"] != "in-progress"
        || transition["to_status"] != "pending"
    {
        return None;
    }
    let attempt = transition["deferred_attempt"].as_str()?;
    let execution = events.iter().rev().find(|event| {
        matches!(
            event["phase"].as_str(),
            Some("agent-execution" | "verification-repair")
        ) && event["attempt_id"].as_str() == Some(attempt)
            && event["refinement_token"].is_string()
    })?;
    let phase = execution["phase"].as_str()?;
    let token = execution["refinement_token"].as_str()?;
    let reason = execution["stderr"].as_str()?;
    let previous = execution["architect_guidance"].as_str();
    (execution["deferred"] == true && handoff.sign(phase, attempt, reason, previous) == token)
        .then_some(Referral {
            attempt,
            reason,
            previous,
            verification_failure: phase == "verification-repair",
        })
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prepare(
    context: &TaskContext,
    queue: &TaskQueue,
    task: &Task,
    policy: &str,
    secret: &[u8],
    lock: &TaskLock,
    suite: Option<&Path>,
) -> Result<Handoff> {
    let (mut handoff, root) = state(context, queue, task, policy, secret)?;
    if task.status != TaskStatus::Pending {
        return Ok(handoff);
    }
    // A pause remediated by the architect's assessment carries
    // durable guidance: return it as the handoff so the next
    // dispatch proceeds with it instead of re-pausing. The
    // guidance is consumed once (deleted on read), so a later
    // pause on the same evidence is assessed afresh rather than
    // re-issuing the same direction.
    if let Some(guidance) = take_remediation_guidance(context, task) {
        handoff.guidance = Some(guidance);
        return Ok(handoff);
    }
    let path = existing_attempt_path(&context.component_dir, &task.id);
    let journal = read_attempt_journal(&path)?;
    let Some(referral) = referral(&handoff, &journal.events) else {
        return Ok(handoff);
    };
    let mut documents = BTreeMap::from([("ROOT_CONTRACT.md".to_owned(), root)]);
    for (name, revision) in [
        ("REQUIREMENTS.md", &queue.component.requirements_revision),
        ("CONTRACT.md", &queue.component.contract_revision),
        ("DESIGN.md", &queue.component.design_revision),
    ] {
        documents.insert(
            name.to_owned(),
            read_intent(&context.component_dir.join(name), revision)?,
        );
    }
    if let Some(parent) = &queue.component.parent_contract {
        let config = crate::config::load(&context.project_dir)?;
        let root = context.project_dir.join(config.component_root);
        let (directory, _) = discovery::find_parent_component(&root, &context.component_path)?
            .ok_or_else(|| evidence_error("immediate parent contract is missing"))?;
        documents.insert(
            "PARENT_CONTRACT.md".to_owned(),
            read_intent(&directory.join("CONTRACT.md"), &parent.revision)?,
        );
    }
    documents.insert(
        "STALLED_TASK.json".to_owned(),
        serde_json::to_string_pretty(task)
            .map_err(|error| evidence_error(format!("serialize selected task: {error}")))?,
    );
    if let Some(previous) = referral.previous {
        documents.insert("PREVIOUS_HANDOFF.json".to_owned(), previous.to_owned());
    }
    let public = public_inputs(task, suite)?;
    documents.extend(public.clone());
    let config = crate::config::load(&context.project_dir)?;
    let redactions = evidence_redactions(&config);
    if referral.verification_failure {
        documents.insert(
            "RETAINED_VERIFICATION_FAILURE.txt".to_owned(),
            redact_bounded(referral.reason.to_owned(), &redactions, 12 * 1024),
        );
    }
    let identity = serde_json::to_vec(&(&journal.digest, &documents))
        .map_err(|error| evidence_error(format!("serialize refinement evidence: {error}")))?;
    let key = hmac_sha256(handoff.key.as_bytes(), &identity);
    let directory = context.component_dir.join(".kvist/refinement");
    let retained = directory.join(format!("{key}.json"));
    let sign = |reason: &str| hmac_sha256(key.as_bytes(), reason.as_bytes());
    let deferred = |reason: &str| KvistError::TaskRefinementDeferred {
        task_id: task.public_id().to_owned(),
        reason: format!("Awaiting usable architect guidance; no developer was invoked. {reason}"),
    };
    if crate::contract_tests::metadata(&retained)?.is_some() {
        let held: HeldInput =
            serde_json::from_str(&store::read_text(&retained)?).map_err(|error| {
                evidence_error(format!("invalid retained refinement hold: {error}"))
            })?;
        if held.signature != sign(&held.reason) {
            return Err(evidence_error(
                "retained refinement hold is not authenticated",
            ));
        }
        return Err(deferred(&format!(
            "{} Supply the missing input before retrying; the architect was not asked again on unchanged evidence.",
            held.reason
        )));
    }
    // A developer that asked for a missing producer input (rather than
    // stalling generically) gets a durable, signed gap record. A later
    // dispatch on the same evidence fails fast with the recorded gap
    // and the producer-scheduling remedy, instead of re-running the
    // developer and the architect on unchanged evidence.
    let gap_path = directory.join(format!("{key}-producer-gap.json"));
    if let Some((need, checked, unblocks)) = producer_gap_from_reason(referral.reason) {
        let gap_signature = hmac_sha256(
            key.as_bytes(),
            format!("producer-gap\n{need}\n{checked}\n{unblocks}").as_bytes(),
        );
        if crate::contract_tests::metadata(&gap_path)?.is_some() {
            let stored: ProducerGap =
                serde_json::from_str(&store::read_text(&gap_path)?).map_err(|error| {
                    evidence_error(format!("invalid retained producer gap: {error}"))
                })?;
            if stored.signature != gap_signature {
                return Err(evidence_error("retained producer gap is not authenticated"));
            }
            return Err(deferred(&format!(
                "producer gap (unchanged evidence): need: {}; checked: {}; unblocks: {}. \
                 Supply the input, or schedule a producer delivery for it (the architect can \
                 propose one via queue operations); the developer was not re-invoked.",
                redact_bounded(stored.need.clone(), &redactions, 1024),
                redact_bounded(stored.checked.clone(), &redactions, 1024),
                redact_bounded(stored.unblocks.clone(), &redactions, 1024),
            )));
        }
        let record = serde_json::to_string(&ProducerGap {
            need,
            checked,
            unblocks,
            signature: gap_signature,
        })
        .map_err(|error| evidence_error(format!("serialize producer gap: {error}")))?;
        store::directory(&directory)?;
        store::write_new(&gap_path, &record)?;
    }
    blad::diagnostic!(
        "Task `{}` is pending. Asking the architect for a more concrete handoff.",
        task.public_id()
    );
    let result = decisions::ask_architect(
        context,
        &task.id,
        "decision-task-refinement",
        serde_json::json!({
            "task_id":task.id,
            "attempt_id":referral.attempt,
            "stall":redact_bounded(referral.reason.to_owned(), &redactions, 4096),
            "verification_failure":referral.verification_failure,
            "max_steps":MAX_STEPS,
        }),
        documents,
    );
    if result
        .as_ref()
        .err()
        .is_some_and(|error| crate::agent::error_stop(error) == sav::runtime::StopReason::Cancelled)
        || sav::take_interrupted()
    {
        return Err(KvistError::TaskRunCancelled {
            task_id: task.public_id().to_owned(),
            reason: "Interrupted during architect refinement; the task remains pending.".into(),
        });
    }
    // The architect may have proposed validated TODOS.yaml operations
    // (e.g. adding a fixture/handoff task for a missing input). Apply
    // them before judging the advice, so a plan that depends on new
    // queue work is not discarded for want of it.
    let operations = result
        .as_ref()
        .ok()
        .map(|(_, ops)| ops.clone())
        .unwrap_or_default();
    if !operations.is_empty() {
        match queue_ops::apply_architect_operations(&context.project_dir, &operations) {
            Ok(notes) => {
                for note in notes {
                    blad::diagnostic!("Architect queue change: {note}");
                }
            }
            Err(error) => {
                return Err(deferred(&redact_bounded(
                    format!("architect queue change rejected: {error}"),
                    &redactions,
                    2048,
                )));
            }
        }
    }
    let advice = result
        .map(|(report, _)| report)
        .and_then(|report| parse_advice(&report, &redactions))
        .map_err(|error| deferred(&redact_bounded(error.to_string(), &redactions, 2048)))?;
    lock.revalidate()?;
    validate_continuous_context(&context.project_dir, &context.component_path)?;
    if read_queue(&context.component_dir)? != *queue
        || read_attempt_journal(&path)?.digest != journal.digest
        || state(context, queue, task, policy, secret)?.0.key != handoff.key
        || public_inputs(task, suite)? != public
        || checked_execution_approval(
            &context.project_dir,
            &crate::config::load(&context.project_dir)?,
        )?
        .0
        .approval_digest
            != policy
    {
        return Err(evidence_error(
            "task, intent, or approved execution policy changed during architect refinement",
        ));
    }
    let reason = match &advice {
        Advice::NeedsInput { reason } => format!("missing input: {reason}"),
        Advice::Plan { .. } => {
            let guidance = serde_json::to_string_pretty(&advice).map_err(|error| {
                evidence_error(format!("serialize architect handoff guidance: {error}"))
            })?;
            if referral.previous != Some(guidance.as_str()) {
                blad::diagnostic!("Retrying `{}` with architect guidance.", task.public_id());
                handoff.guidance = Some(guidance);
                return Ok(handoff);
            }
            "the architect repeated guidance that did not advance the task".into()
        }
    };
    let record = serde_json::to_string(&HeldInput {
        signature: sign(&reason),
        reason: reason.clone(),
    })
    .map_err(|error| evidence_error(format!("serialize refinement hold: {error}")))?;
    store::directory(&directory)?;
    store::write_new(&retained, &record)?;
    Err(deferred(&reason))
}

/// Reads and consumes the most recent architect remediation
/// guidance for `task`, if its capture is still the current one.
/// Guidance is written by `decisions::apply_remediation` under
/// `.kvist/decisions/<identity>.guidance.json`; consuming deletes
/// the file so the same direction is never issued twice.
fn take_remediation_guidance(context: &TaskContext, task: &Task) -> Option<String> {
    let directory = context.component_dir.join(".kvist/decisions");
    let mut candidates = Vec::new();
    for entry in std::fs::read_dir(&directory).ok()?.take(256) {
        let entry = entry.ok()?;
        let path = entry.path();
        if path.extension().and_then(|ext| ext.to_str()) != Some("json")
            || !path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.ends_with(".guidance.json"))
        {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        candidates.push((metadata.modified().ok()?, path));
    }
    candidates.sort_by_key(|(modified, _)| *modified);
    for (_, path) in candidates.into_iter().rev() {
        let Ok(text) = decisions::bounded_read(&path) else {
            continue;
        };
        let Ok(record) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if record.get("task_id").and_then(serde_json::Value::as_str) != Some(task.id.as_str()) {
            continue;
        }
        let Some(guidance) = record
            .get("guidance")
            .and_then(serde_json::Value::as_str)
            .filter(|text| !text.trim().is_empty())
            .map(str::to_owned)
        else {
            continue;
        };
        // Consume before returning: a failed dispatch must not
        // re-issue the same guidance on the next attempt.
        let _ = std::fs::remove_file(&path);
        return Some(guidance);
    }
    None
}

fn public_inputs(task: &Task, suite: Option<&Path>) -> Result<BTreeMap<String, String>> {
    let Some(suite) = suite else {
        return Ok(BTreeMap::new());
    };
    task.required_read_paths
        .iter()
        .filter_map(|path| {
            let relative = Path::new(path).strip_prefix("tests").ok()?;
            let file = crate::contract_tests::only_name(relative)?;
            Some(store::read_text(&suite.join(file)).map(|text| (path.clone(), text)))
        })
        .collect()
}

fn parse_advice(report: &str, redactions: &[String]) -> Result<Advice> {
    let mut advice: Advice = serde_json::from_str(report)
        .map_err(|error| evidence_error(format!("invalid architect handoff: {error}")))?;
    let bounded = |text: &str| !text.trim().is_empty() && text.len() <= MAX_FIELD_BYTES;
    match &mut advice {
        Advice::NeedsInput { reason } if bounded(reason) => {
            *reason = redact_bounded(std::mem::take(reason), redactions, MAX_FIELD_BYTES);
        }
        Advice::Plan { steps } if (1..=MAX_STEPS).contains(&steps.len()) => {
            let mut seen = BTreeSet::new();
            for step in steps {
                for field in [&mut step.change, &mut step.example, &mut step.check] {
                    if !bounded(field) {
                        return Err(evidence_error(
                            "each architect step needs a bounded change, example and check",
                        ));
                    }
                    *field = crate::presentation::redact(field, redactions);
                    if !bounded(field) {
                        return Err(evidence_error(
                            "redacted architect guidance exceeds the step budget",
                        ));
                    }
                }
                if !seen.insert(step.change.trim()) {
                    return Err(evidence_error("architect repeated a step"));
                }
            }
        }
        _ => {
            return Err(evidence_error(
                "architect supplied no usable steps or missing input",
            ));
        }
    }
    Ok(advice)
}

fn read_intent(path: &Path, revision: &str) -> Result<String> {
    let text = decisions::bounded_read(path)?;
    if digest(text.as_bytes()) != revision {
        return Err(evidence_error(
            "approved intent changed before architect refinement",
        ));
    }
    Ok(text)
}

fn evidence_error(reason: impl Into<String>) -> KvistError {
    KvistError::AgentEvidenceFailed {
        reason: reason.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn remediation_guidance_is_consumed_once_and_only_for_its_task() {
        let temporary = tempfile::tempdir().unwrap();
        let context = TaskContext {
            project_dir: temporary.path().to_path_buf(),
            component_path: PathBuf::from("."),
            component_dir: temporary.path().join("src"),
        };
        let directory = context.component_dir.join(".kvist/decisions");
        fs::create_dir_all(&directory).unwrap();
        let record = serde_json::json!({
            "schema_version": 1,
            "capture": "decision-x",
            "task_id": "t1",
            "guidance": "Proceed with the registered path.",
            "reason": "Intent settles the direction.",
        });
        fs::write(
            directory.join("decision-x.guidance.json"),
            serde_json::to_string(&record).unwrap(),
        )
        .unwrap();
        let mut task: Task = serde_yaml::from_str(
            "id: t1\ntitle: t\ndescription: d\ncontext: c\npurpose: p\nexpected_outcome: o\nkind: implementation\nstatus: pending\ndepends_on: []\nrequirements: []\ntimestamps:\n  created_at: '2026-01-01T00:00:00Z'\n  updated_at: '2026-01-01T00:00:00Z'\n  completed_at: null\nblocked_reason: null\n",
        )
        .unwrap();
        assert_eq!(
            take_remediation_guidance(&context, &task).as_deref(),
            Some("Proceed with the registered path.")
        );
        // Consumed: a second dispatch gets nothing, and another
        // task never sees this guidance.
        assert!(take_remediation_guidance(&context, &task).is_none());
        task.id = "t2".into();
        assert!(take_remediation_guidance(&context, &task).is_none());
    }

    #[test]
    fn referral_requires_the_committed_deferral_and_authentic_attempt_evidence() {
        let handoff = Handoff {
            key: "current definition and policy key".into(),
            guidance: Some("previous example".into()),
        };
        let attempt = "attempt-0001";
        let reason = "No confirmed change after refocus.";
        let execution = json!({
            "phase":"agent-execution", "attempt_id":attempt, "stderr":reason, "deferred":true,
            "architect_guidance":handoff.guidance,
            "refinement_token":handoff.token("agent-execution", attempt, reason),
        });
        let transition = json!({
            "phase":"committed", "from_status":"in-progress", "to_status":"pending",
            "deferred_attempt":attempt,
        });
        let mut events = vec![execution];
        assert!(referral(&handoff, &events).is_none());
        events.push(transition);
        assert_eq!(referral(&handoff, &events).unwrap().reason, reason);
        let changed = Handoff {
            key: "different definition".into(),
            guidance: None,
        };
        assert!(referral(&changed, &events).is_none());
        events[0]["phase"] = json!("verification-repair");
        assert!(referral(&handoff, &events).is_none());
        events[0]["refinement_token"] =
            json!(handoff.token("verification-repair", attempt, reason));
        assert!(referral(&handoff, &events).unwrap().verification_failure);
        events[0]["architect_guidance"] = json!("replacement example");
        assert!(referral(&handoff, &events).is_none());
    }
}
