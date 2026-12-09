//! A clean authoring stall is a handoff, not a new source of task authority.

use super::*;

const MAX_FIELD_BYTES: usize = 1024;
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

pub(super) fn prepare(
    context: &TaskContext,
    queue: &TaskQueue,
    task: &Task,
    policy: &str,
    secret: &[u8],
    lock: &TaskLock,
) -> Result<Handoff> {
    let (mut handoff, root) = state(context, queue, task, policy, secret)?;
    if task.status != TaskStatus::Pending {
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
    eprintln!(
        "Task `{}` is pending. Asking the architect for a more concrete handoff.",
        task.public_id()
    );
    let config = crate::config::load(&context.project_dir)?;
    let redactions = evidence_redactions(&config);
    if referral.verification_failure {
        documents.insert(
            "RETAINED_VERIFICATION_FAILURE.txt".to_owned(),
            redact_bounded(referral.reason.to_owned(), &redactions, 12 * 1024),
        );
    }
    let result = decisions::ask(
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
    let guidance = result
        .and_then(|report| parse_advice(&report, &redactions))
        .and_then(|guidance| {
            if referral.previous == Some(guidance.as_str()) {
                return Err(evidence_error(
                    "the architect repeated guidance that did not advance the task",
                ));
            }
            Ok(guidance)
        })
        .map_err(|error| KvistError::TaskRefinementDeferred {
            task_id: task.public_id().to_owned(),
            reason: format!(
                "Awaiting usable architect guidance; no developer was invoked. {}",
                redact_bounded(error.to_string(), &redactions, 2048)
            ),
        })?;
    lock.revalidate()?;
    validate_continuous_context(&context.project_dir, &context.component_path)?;
    if read_queue(&context.component_dir)? != *queue
        || read_attempt_journal(&path)?.digest != journal.digest
        || state(context, queue, task, policy, secret)?.0.key != handoff.key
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
    eprintln!("Retrying `{}` with architect guidance.", task.public_id());
    handoff.guidance = Some(guidance);
    Ok(handoff)
}

fn parse_advice(report: &str, redactions: &[String]) -> Result<String> {
    let mut advice: Advice = serde_json::from_str(report)
        .map_err(|error| evidence_error(format!("invalid architect handoff: {error}")))?;
    let bounded = |text: &str| !text.trim().is_empty() && text.len() <= MAX_FIELD_BYTES;
    match &mut advice {
        Advice::NeedsInput { reason } if bounded(reason) => {
            return Err(evidence_error(format!("missing input: {reason}")));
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
    serde_json::to_string_pretty(&advice)
        .map_err(|error| evidence_error(format!("serialize architect handoff guidance: {error}")))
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
