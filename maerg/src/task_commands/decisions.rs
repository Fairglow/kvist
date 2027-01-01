//! Human-directed, staged decisions; only exact approved plans change intent.

use super::*;
use crate::agent::review::ReviewEvidence;

mod engine;
pub(crate) mod planning;
mod types;
pub(super) use engine::review_storage;
pub use engine::shortcuts::ResponseAction;
pub use types::{Action, Disposition, DocumentEdit, Draft, TaskDefinition, TaskEdit};
use types::{Capture, IntentReview, Plan, Selection};
#[cfg(test)]
mod tests;

const DIRECTORY: &str = ".kvist/decisions";
// Sanity bounds for persisted decision records: far above any real
// decision (a few KiB), only stopping pathological records.
const MAX_FILE: u64 = 2 * 1024 * 1024;
const MAX_TOTAL: usize = 16 * 1024 * 1024;

/// Verifies there is no interrupted decision transaction before ordinary mutation.
pub(crate) fn ensure_no_pending(component_dir: &Path) -> Result<()> {
    engine::ensure_no_pending(component_dir)
}

pub(super) fn recognizes_retired_journal(component_dir: &Path, journal: &Path) -> Result<bool> {
    engine::recognizes_retired_journal(component_dir, journal)
}

/// Both JSON and human command dispatch share this result.
#[derive(Debug, Serialize)]
pub struct Output {
    pub message: String,
    pub markdown_path: Option<PathBuf>,
    pub plan_id: Option<String>,
    pub approval: Option<String>,
    pub actions: Vec<ResponseAction>,
    #[serde(skip)]
    details: Option<serde_json::Value>,
}

impl Output {
    pub(crate) fn response(&self) -> serde_json::Value {
        // Prose is carried under Markdown-rendered fields, never as
        // a free-text blob: `message` and `rationale` are the
        // user-readable text, `details` the structured facts.
        let rationale = self
            .message
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("Decision.")
            .to_owned();
        serde_json::json!({
            "message": self.message,
            "rationale": rationale,
            "details": self.details,
            "markdown_path": self.markdown_path.as_deref().map(Path::to_string_lossy),
            "plan_id": self.plan_id,
            "approval": self.approval,
            "actions": self.actions,
        })
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Alternative {
    id: String,
    title: String,
    consequences: String,
    recommendation: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Alternatives {
    summary: String,
    options: Vec<Alternative>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Exchange {
    question: String,
    answer: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Conversation {
    schema_version: u32,
    capture: String,
    task_id: String,
    exchanges: Vec<Exchange>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema_version: u32,
    capture: String,
    task_id: String,
    discussion: String,
    alternatives: Alternatives,
}

/// The architect's verdict on whether a pause is a genuine human
/// decision. `human` keeps the pause; `remediable` pushes the
/// pause back to the developer with bounded guidance; `not-a-decision`
/// converts the pause to `blocked` because no choice exists.
/// Persisted once per capture revision so the verdict is never
/// re-issued on unchanged evidence.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
enum AssessmentVerdict {
    Human,
    Remediable,
    NotADecision,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Assessment {
    schema_version: u32,
    capture: String,
    task_id: String,
    verdict: AssessmentVerdict,
    reason: String,
    guidance: String,
    /// Set when the host consumed the verdict (returned the task to
    /// `pending` or `blocked`), so a re-pause on the same revision
    /// never re-issues the same remediation.
    #[serde(default)]
    applied: bool,
    authentication_tag: String,
}

/// Executes decision support without granting task execution or implementation approval.
pub fn execute(project_dir: &Path, component: &Path, action: Option<Action>) -> Result<Output> {
    let context = engine::context_for(project_dir, component)?;
    for directory in [
        context.component_dir.join(".kvist"),
        context.component_dir.join(DIRECTORY),
    ] {
        match fs::symlink_metadata(&directory) {
            Ok(metadata) if metadata.is_dir() && !is_link_like(&metadata) => {}
            Ok(_) => {
                return Err(decision_error(
                    "decision state ancestors must be real non-link directories",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect decision state ancestor",
                    path: directory,
                    source,
                });
            }
        }
    }
    let action = match action.unwrap_or(Action::Show { task_id: None }) {
        Action::Do { number } => {
            let (command, response) = engine::shortcuts::resolve(&context, number)?;
            blad::diagnostic!("Decision response {number}: {}", response.description);
            match command {
                engine::shortcuts::Command::OptionPlan {
                    task,
                    catalog_digest,
                    option,
                    ..
                } => Action::Plan {
                    task: Some(task),
                    option: Some(option),
                    catalog: Some(catalog_digest),
                    guidance: None,
                    import: None,
                    review_exception: None,
                },
                engine::shortcuts::Command::ApplyPlan {
                    plan_id,
                    approval,
                    continue_run,
                    ..
                } => Action::Apply {
                    plan_id,
                    approve: approval,
                    continue_run,
                },
                engine::shortcuts::Command::Schedule { plan_id, approval } => {
                    return planning::apply(project_dir, component, &plan_id, &approval);
                }
                engine::shortcuts::Command::Dismiss { task } => {
                    return dismiss(project_dir, component, Some(&task), None);
                }
            }
        }
        action => action,
    };
    match action {
        Action::Actions => {
            let actions = engine::shortcuts::discover(&context)?;
            let mut output = response(
                format!("# Decisions: {}", component_argument(component)),
                None,
            );
            output.actions = actions;
            output.details = Some(serde_json::json!({
                "guidance": "Use a numbered response only after reviewing its current effects.",
            }));
            Ok(output)
        }
        Action::Show { task_id } => show(project_dir, component, task_id.as_deref()),
        Action::Options { task, all } => {
            if all {
                options_all(project_dir, component)
            } else {
                options(project_dir, component, task.as_deref())
            }
        }
        Action::Dismiss { task, approve } => {
            dismiss(project_dir, component, task.as_deref(), approve.as_deref())
        }
        Action::Discuss { message, task } => {
            discuss(project_dir, component, task.as_deref(), &message)
        }
        Action::Plan {
            task,
            option,
            catalog,
            guidance,
            import,
            review_exception,
        } => prepare(
            project_dir,
            component,
            task.as_deref(),
            Selection {
                option,
                guidance: guidance.unwrap_or_default(),
            },
            import.as_deref(),
            review_exception,
            catalog,
        ),
        Action::Apply {
            plan_id,
            approve,
            continue_run,
        } => {
            if engine::load_plan(project_dir, component, &plan_id)?
                .input
                .task
                .is_none()
            {
                if continue_run {
                    return Err(decision_error(
                        "a new-work plan only schedules work; apply it first, then run ready tasks separately",
                    ));
                }
                return planning::apply(project_dir, component, &plan_id, &approve);
            }
            let plan = engine::apply(project_dir, component, &plan_id, &approve)?;
            let mut message = "Applied exact decision plan. Intent and scheduling were accepted; implementation and findings were not approved. No Git commit was created.".to_owned();
            if continue_run {
                let item = plan
                    .input
                    .task
                    .as_ref()
                    .and_then(|task| task.item.as_deref());
                if item.is_some() && plan.disposition == Disposition::Withdraw {
                    message
                        .push_str("\nThe selected task was withdrawn; no other task was started.");
                } else {
                    let outcome = run_task_or_item(project_dir, component, item, false).map_err(|error| {
                        decision_error(&format!(
                            "plan `{}` was applied and recorded, but ordinary continuation stopped: {error}. \
                             Its accepted effects remain; inspect the task diagnostic and decision receipt before resuming.",
                            plan.id
                        ))
                    })?;
                    message.push_str(&format!("\n{outcome}"));
                }
            }
            Ok(Output {
                message,
                markdown_path: Some(plan_markdown(project_dir, component, &plan.id)?),
                plan_id: Some(plan.id),
                approval: Some(plan.approval),
                actions: Vec::new(),
                details: None,
            })
        }
        Action::Do { .. } => Err(decision_error("unresolved numbered response")),
    }
}

fn response(message: String, path: Option<PathBuf>) -> Output {
    Output {
        message,
        markdown_path: path,
        plan_id: None,
        approval: None,
        actions: Vec::new(),
        details: None,
    }
}

pub(crate) fn krona_preview(
    project: &Path,
    component: &Path,
    id: &str,
) -> Result<(String, String)> {
    engine::operator_preview(project, component, id)
}

pub(crate) fn krona_apply(
    project: &Path,
    component: &Path,
    id: &str,
    approval: &str,
) -> Result<PathBuf> {
    let context = engine::context_for(project, component)?;
    engine::operator_apply(project, component, id, approval)?;
    Ok(context
        .component_dir
        .join(DIRECTORY)
        .join(format!("{id}.applied.json")))
}

/// Loads authenticated response numbers for completion without writes or inference.
pub fn response_actions(project: &Path, component: &Path) -> Result<Vec<ResponseAction>> {
    engine::shortcuts::list(&engine::context_for(project, component)?)
}

/// A decision is a human choice, not a failure: only a task in
/// `awaiting-decision` (an agent pause needing a human ruling) is a
/// decision. A `blocked` task is a failure to retry, classify, or
/// fix, and is inspected with `kvist status COMPONENT TASK` instead.
/// `decision` therefore never lists or renders blocked tasks, so a
/// user searching for a real decision is never buried under
/// verification failures. Read-only inspection uses only the
/// queue: no capture guards, so an unrelated fenced task in the
/// component cannot hide a decision that is ready to be made.
/// The first sentence of a reason, capped at 200 characters: the
/// short, brief form a table or a list entry can carry. The full
/// reason stays available on the single-task view.
fn first_sentence(text: &str) -> String {
    let first_line = text.lines().next().unwrap_or_default().trim();
    let sentence = first_line
        .split_once(". ")
        .map(|(head, _)| head.trim_end_matches('.').to_owned())
        .unwrap_or_else(|| first_line.to_owned());
    if sentence.chars().count() <= 200 {
        return sentence;
    }
    let short: String = sentence.chars().take(199).collect();
    format!("{}…", short.trim_end())
}

/// Whether a decision is worth the user's attention. A stored
/// architect assessment (from auto-preparation) is authoritative:
/// `human` needs a ruling, `remediable`/`not-a-decision` pauses
/// should already have been pushed back, so a still-paused task
/// with such an assessment is flagged for dismissal. Without an
/// assessment, fall back to the facts on record: a pause with
/// generated options and a reason needs a ruling; a pause with no
/// reason, or one whose options have not been generated, is
/// flagged so the user can dismiss it instead of reading it.
/// Returns `(worthy, reason)`.
fn decision_worthiness(
    task: &Task,
    has_options: bool,
    assessment: Option<&Assessment>,
) -> (bool, String) {
    if let Some(assessment) = assessment {
        return match assessment.verdict {
            AssessmentVerdict::Human => (
                true,
                format!(
                    "assessed as a human decision: {}",
                    first_sentence(&assessment.reason)
                ),
            ),
            AssessmentVerdict::Remediable => (
                false,
                format!(
                    "assessed remediable but still paused: {}",
                    first_sentence(&assessment.reason)
                ),
            ),
            AssessmentVerdict::NotADecision => (
                false,
                format!(
                    "assessed as not a decision: {}",
                    first_sentence(&assessment.reason)
                ),
            ),
        };
    }
    let reason = task.blocked_reason.as_deref().unwrap_or("").trim();
    if reason.is_empty() {
        return (
            false,
            "no pause reason recorded; dismiss and retry instead of deciding blind".to_owned(),
        );
    }
    if !has_options {
        return (
            false,
            "no options generated yet; generate options first, or dismiss and retry".to_owned(),
        );
    }
    (
        true,
        "pause reason recorded and options generated; a ruling is needed".to_owned(),
    )
}

/// The stored, authenticated assessment for the task's current
/// capture revision, if one exists. Read-only and best-effort:
/// any failure reports no assessment, so the overview never hides
/// a decision.
fn decision_assessment_remembered(context: &TaskContext, task: &Task) -> Option<Assessment> {
    let input = engine::capture(
        &context.project_dir,
        &context.component_path,
        Some(task.public_id()),
    )
    .ok()?;
    let identity = capture_id(&input).ok()?;
    let path = context
        .component_dir
        .join(DIRECTORY)
        .join(format!("{identity}.assessment.json"));
    let text = read_optional_file(&path).ok()??;
    let assessment: Assessment = strict_parse(&text).ok()?;
    if assessment.capture != identity || assessment.task_id != task.id {
        return None;
    }
    if assessment.authentication_tag
        != assessment_tag(&assessment, &engine::review_storage::secret(context).ok()?)
    {
        return None;
    }
    Some(assessment)
}

/// One decision's short overview: what it is about, why it paused,
/// whether it is worth attention, and how to proceed. Shared by
/// the list view and the single-task view so both stay brief.
fn decision_overview(
    task: &Task,
    has_options: bool,
    assessment: Option<&Assessment>,
) -> serde_json::Value {
    let reason = task
        .blocked_reason
        .as_deref()
        .unwrap_or("No reason recorded.");
    let reason = reason
        .split_once(". Human-readable summary: ")
        .map_or(reason, |(text, _)| text);
    let (worthy, worthiness) = decision_worthiness(task, has_options, assessment);
    serde_json::json!({
        "task_id": task.public_id(),
        "title": task.title,
        "phase": task.phase_label(),
        "status": task.status,
        "about": first_sentence(&task.description),
        "why_paused": first_sentence(reason),
        "options_generated": has_options,
        "worth_user_attention": worthy,
        "worthiness": worthiness,
        "assessment": assessment.map(|assessment| serde_json::json!({
            "verdict": assessment.verdict,
            "reason": assessment.reason,
            "applied": assessment.applied,
        })),
    })
}

fn decision_summary(component: &Path, task: &Task, overview: &serde_json::Value) -> String {
    let component = component_argument(component);
    let task_id = shell_token(task.public_id());
    let worthy = overview["worth_user_attention"].as_bool().unwrap_or(false);
    let next = if worthy {
        format!(
            "decide: `kvist decision {component} show {task_id}` (options: `kvist decision {component} options --task {task_id}`)"
        )
    } else {
        format!("dismiss: `kvist decision {component} dismiss {task_id}` (preview, then approve)")
    };
    format!(
        "- `{}` — {}\n  About: {}\n  Why paused: {}\n  Worth attention: {} — {}\n  Next: {next}",
        task.public_id(),
        task.title,
        overview["about"].as_str().unwrap_or(""),
        overview["why_paused"].as_str().unwrap_or(""),
        if worthy { "yes" } else { "no" },
        overview["worthiness"].as_str().unwrap_or(""),
    )
}

/// Whether options for this task have already been generated and
/// remembered for the current revision. Read-only: a capture
/// failure (a fenced task, a lock) simply reports "not
/// remembered", so the overview never hides a decision.
fn decision_options_remembered(context: &TaskContext, task: &Task) -> bool {
    let Ok(input) = engine::capture(
        &context.project_dir,
        &context.component_path,
        Some(task.public_id()),
    ) else {
        return false;
    };
    let Ok(identity) = capture_id(&input) else {
        return false;
    };
    let path = context
        .component_dir
        .join(DIRECTORY)
        .join(format!("{identity}.options.json"));
    let Ok(Some(text)) = read_optional_file(&path) else {
        return false;
    };
    matches!(current_catalog(&input, &text), Ok(Some(_)))
}

fn show(project_dir: &Path, component: &Path, task_id: Option<&str>) -> Result<Output> {
    let context = engine::context_for(project_dir, component)?;
    let queue = read_queue(&context.component_dir)?;
    let decisions = crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(|task| task.status == TaskStatus::AwaitingDecision)
        .collect::<Vec<_>>();
    if task_id.is_none() && decisions.is_empty() {
        let mut output = response(
            "# Decisions\n\nNo task is awaiting a human decision.".into(),
            None,
        );
        output.details = Some(serde_json::json!({"decisions": []}));
        return Ok(output);
    }
    if task_id.is_none() && decisions.len() != 1 {
        // Each decision gets a short, brief but informative overview:
        // what it is about, why it paused, whether it is worth the
        // user's attention, and how to proceed. The full detail
        // stays one command away.
        let summaries: Vec<String> = decisions
            .iter()
            .map(|task| {
                let has_options = decision_options_remembered(&context, task);
                let assessment = decision_assessment_remembered(&context, task);
                decision_summary(
                    component,
                    task,
                    &decision_overview(task, has_options, assessment.as_ref()),
                )
            })
            .collect();
        let mut output = response(
            format!(
                "# Decisions\n\n**Awaiting a decision:** {}\n\n{}\n\nFull detail: `kvist decision {} show TASK_ID`. Generate options for all: `kvist decision {} options --all`.",
                decisions.len(),
                summaries.join("\n"),
                component_argument(component),
                component_argument(component),
            ),
            None,
        );
        output.details = Some(serde_json::json!({
            "decisions": decisions.iter().map(|task| {
                decision_overview(
                    task,
                    decision_options_remembered(&context, task),
                    decision_assessment_remembered(&context, task).as_ref(),
                )
            }).collect::<Vec<_>>(),
            "guidance": "Use `decision show TASK_ID` to inspect one decision. Blocked tasks are failures, not decisions: inspect them with `kvist status COMPONENT TASK`.",
        }));
        return Ok(output);
    }
    let task = match task_id {
        Some(id) => crate::task_queue::current_phase(&queue.tasks, id),
        None => decisions.first().copied(),
    }
    .ok_or_else(|| decision_error("the requested task is not in the current queue"))?;
    let status = crate::task_queue::visible_status(task, status_name(task.status));
    if task.status != TaskStatus::AwaitingDecision {
        return Err(decision_error(&format!(
            "task `{}` is `{status}`, not a decision; inspect it with `kvist status {} {}`",
            task.public_id(),
            component_argument(component),
            shell_token(task.public_id()),
        )));
    }
    let reason = task
        .blocked_reason
        .as_deref()
        .unwrap_or("No reason recorded.");
    let reason = reason
        .split_once(". Human-readable summary: ")
        .map_or(reason, |(text, _)| text);
    let overview = decision_overview(
        task,
        decision_options_remembered(&context, task),
        decision_assessment_remembered(&context, task).as_ref(),
    );
    let mut message = format!(
        "# {}\n\n**Task:** `{}`  \n**Phase:** {}  \n**State:** `{status}`  \n**About:** {}\n\n## Why execution paused\n\n{reason}\n\n{}",
        task.title,
        task.public_id(),
        task.phase_label(),
        overview["about"].as_str().unwrap_or(""),
        task.description
    );
    let brief = saved_brief(task, reason);
    // Numbered responses are best-effort: they require a full
    // capture, which an unrelated fenced task may refuse. The
    // decision itself must stay inspectable, so a capture failure
    // yields no responses rather than hiding the decision.
    let mut actions =
        engine::shortcuts::list_for_task(&context, task.public_id()).unwrap_or_default();
    // A numbered dismiss preview next to the option plans: the
    // common case is that a pause is not a real decision, and
    // dismissing should be one numbered response away. Only when
    // the registry has no dismiss entry for this task yet.
    if !actions
        .iter()
        .any(|action| action.description.contains("Preview dismissing"))
        && let Ok(mut previews) =
            engine::shortcuts::dismiss_previews(&context, std::slice::from_ref(task))
    {
        actions.append(&mut previews);
    }
    // Inline the retained proposal patch when one exists, so the
    // human can decide from `show` alone instead of hunting a
    // hash-named file under `.kvist/authoring/proposals`.
    if let Some(proposal) = latest_proposal(&context.component_dir) {
        message.push_str(&format!(
            "\n\n## Retained proposal (advisory, not applied)\n\n{}\n\n```diff\n{}\n```",
            proposal.summary, proposal.patch
        ));
    }
    message.push_str(&format!(
        "\n\n**Worth attention:** {} — {}\n",
        if overview["worth_user_attention"].as_bool().unwrap_or(false) {
            "yes"
        } else {
            "no"
        },
        overview["worthiness"].as_str().unwrap_or("")
    ));
    message.push_str("\n\n## Saved brief\n\n");
    message.push_str(brief["text"].as_str().unwrap_or_default());
    message.push_str("\n\n");
    message.push_str(&instructions(component, task.public_id()));
    let mut output = response(message, None);
    output.actions = actions;
    output.details = Some(serde_json::json!({
        "task_id": task.public_id(), "phase": task.phase_label(), "status": task.status,
        "title": task.title, "reason": reason, "description": task.description,
        "overview": overview,
        "brief": brief,
        "guidance": instructions(component, task.public_id()),
    }));
    Ok(output)
}

/// The saved brief for a paused task: the queue-backed facts an
/// operator needs to decide without model access, assembled from
/// the task record alone (no inference). Carried in `show` as
/// `details.brief` with `saved: true` identifying it as the
/// persisted brief, and rendered as the `## Saved brief` section of
/// the human message. Because it is derived from the queue, it is
/// always current: changing the task's inputs changes the brief,
/// and no stale brief can be offered.
fn saved_brief(task: &Task, reason: &str) -> serde_json::Value {
    let mut text = format!(
        "Task: `{}` ({})\nState: `{}`\nWhy execution paused: {reason}\nDescription: {}",
        task.public_id(),
        task.phase_label(),
        status_name(task.status),
        task.description
    );
    if !task.context.is_empty() {
        text.push_str(&format!("\nContext: {}", task.context));
    }
    if !task.purpose.is_empty() {
        text.push_str(&format!("\nPurpose: {}", task.purpose));
    }
    if !task.expected_outcome.is_empty() {
        text.push_str(&format!("\nExpected outcome: {}", task.expected_outcome));
    }
    if !task.requirements.is_empty() {
        text.push_str(&format!("\nRequirements: {}", task.requirements.join(", ")));
    }
    if !task.regression_tests.is_empty() {
        text.push_str(&format!(
            "\nRegression tests: {}",
            task.regression_tests.join(", ")
        ));
    }
    serde_json::json!({
        "saved": true,
        "task_id": task.public_id(),
        "title": task.title,
        "text": text,
    })
}

fn instructions(component: &Path, task: &str) -> String {
    let component = component_argument(component);
    let task = shell_token(task);
    format!(
        "## Next steps\n\n\
         - Ask/clarify: `kvist decision {component} discuss 'Your question' --task {task}`.\n\
         - Get stable options: `kvist decision {component} options --task {task}`.\n\
         - Stage a choice: `kvist decision {component} plan --task {task} --option OPTION_ID [--guidance 'Additional direction']`.\n\
         - Reject/redirect: `kvist decision {component} plan --task {task} --guidance 'Reject the suggestions; instead ...'`.\n\
         - Dismiss and retry: preview `kvist decision {component} dismiss {task}` and use its exact approval. \
         This returns the task to pending without inference or file rollback; unchanged evidence may cause the same pause.\n\
         - Withdraw: request an explicit withdrawal plan with reasons and the entire dependent closure; this never marks work completed.\n\
         - Manual/offline: `kvist decision {component} plan --task {task} --import draft.json --review-exception 'My explicit intent-review exception'`.\n\n\
         Planning changes nothing controlled. Inspect the generated Markdown and exact JSON plan; \
         use its printed `apply PLAN_ID --approve SHA256 [--continue]` command only after choosing its complete effects. \
         Approval acknowledges advisory findings or the recorded exception, not compliance. \
         Failed/unknown attempts must be recovered before planning. Do not edit TODOS.yaml or delete execution evidence."
    )
}

/// Generate options for every task awaiting a decision in the
/// component. Each task is handled through the same path as a
/// single `options` call, so a task whose options are already
/// remembered for the current revision is reported as such and not
/// regenerated. A failure on one task is reported and does not stop
/// the others; the result names what happened per task.
fn options_all(project: &Path, component: &Path) -> Result<Output> {
    let context = engine::context_for(project, component)?;
    let queue = read_queue(&context.component_dir)?;
    let decisions = crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(|task| task.status == TaskStatus::AwaitingDecision)
        .collect::<Vec<_>>();
    if decisions.is_empty() {
        let mut output = response(
            "# Decision alternatives\n\nNo task is awaiting a human decision.".into(),
            None,
        );
        output.details = Some(serde_json::json!({"decisions": []}));
        return Ok(output);
    }
    let mut lines = Vec::new();
    let mut results = Vec::new();
    for task in &decisions {
        let remembered = decision_options_remembered(&context, task);
        match options(project, component, Some(task.public_id())) {
            Ok(output) => {
                let outcome = if remembered {
                    "remembered"
                } else {
                    "generated"
                };
                lines.push(format!(
                    "- `{}`: {outcome} ({} options)",
                    task.public_id(),
                    output
                        .details
                        .as_ref()
                        .and_then(|details| details.get("alternatives"))
                        .and_then(|alternatives| alternatives.get("options"))
                        .and_then(serde_json::Value::as_array)
                        .map_or(0, Vec::len)
                ));
                results.push(serde_json::json!({
                    "task_id": task.public_id(),
                    "outcome": outcome,
                    "markdown_path": output.markdown_path,
                }));
            }
            Err(error) => {
                lines.push(format!("- `{}`: failed: {error}", task.public_id()));
                results.push(serde_json::json!({
                    "task_id": task.public_id(),
                    "outcome": "failed",
                    "error": error.to_string(),
                }));
            }
        }
    }
    let mut output = response(
        format!(
            "# Decision alternatives\n\nGenerated or remembered options for {} awaiting decision(s):\n\n{}",
            decisions.len(),
            lines.join("\n")
        ),
        None,
    );
    output.details = Some(serde_json::json!({"decisions": results}));
    Ok(output)
}

/// Dismiss a decision: preview returning the task to `pending`
/// through the recovery path, then apply with the exact approval
/// from the preview. No model is invoked and no file is rolled
/// back; the task simply runs again.
fn dismiss(
    project: &Path,
    component: &Path,
    task: Option<&str>,
    approve: Option<&str>,
) -> Result<Output> {
    let context = engine::context_for(project, component)?;
    let queue = read_queue(&context.component_dir)?;
    let decisions = crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(|task| task.status == TaskStatus::AwaitingDecision)
        .collect::<Vec<_>>();
    let task = match task {
        Some(id) => decisions
            .iter()
            .find(|task| task.public_id() == id)
            .copied()
            .ok_or_else(|| {
                decision_error(&format!(
                    "task `{id}` is not awaiting a decision; dismiss only applies to awaiting-decision tasks"
                ))
            })?,
        None if decisions.len() == 1 => decisions[0],
        None => {
            return Err(decision_error(
                "expected exactly one task awaiting a decision; specify the task ID to dismiss",
            ))
        }
    };
    let report = super::recover_task_retry(project, component, task.public_id(), approve)?;
    let mut message = format!(
        "# Dismiss decision: `{}`\n\n{}\n",
        task.public_id(),
        report.message
    );
    if let Some(token) = report.approval_token() {
        message.push_str(&format!(
            "\nApply this dismissal with:\n\n`kvist decision {} dismiss {} --approve {token}`\n",
            component_argument(component),
            shell_token(task.public_id())
        ));
    }
    let mut output = response(message, None);
    output.details = Some(serde_json::json!({
        "task_id": task.public_id(),
        "approval": report.approval_token(),
        "dismissed": report.approval_token().is_none(),
    }));
    Ok(output)
}

/// Auto-prepares every awaiting-decision task in a component after
/// a run pauses: generates options when none are remembered for the
/// current revision, then assesses whether the pause is a genuine
/// human decision. Called after the operation lock drops (capture
/// refuses under a lock), so this is a sweep, not part of the pause
/// itself. A failure for one task is reported and never fails the
/// run that produced the pause; the task stays awaiting-decision
/// with options still generatable on demand.
pub(super) fn auto_prepare(project_dir: &Path, component: &Path) -> Result<Vec<String>> {
    let context = engine::context_for(project_dir, component)?;
    let queue = read_queue(&context.component_dir)?;
    let decisions = crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(|task| task.status == TaskStatus::AwaitingDecision)
        .collect::<Vec<_>>();
    let mut notes = Vec::new();
    for task in &decisions {
        match auto_prepare_task(project_dir, component, task) {
            Ok(Some(note)) => notes.push(note),
            Ok(None) => {}
            Err(error) => notes.push(format!(
                "auto-preparation for `{}` failed ({error}); options remain generatable with `kvist decision {} options --task {}`",
                task.public_id(),
                component_argument(component),
                shell_token(task.public_id()),
            )),
        }
    }
    Ok(notes)
}

fn auto_prepare_task(project: &Path, component: &Path, task: &Task) -> Result<Option<String>> {
    let (catalog, _text, _markdown, _path) =
        generate_options(project, component, task.public_id())?;
    let identity = catalog.capture.clone();
    // Review phases arbitrate by human authority by design: options
    // are prepared, but the pause is never auto-remediated.
    if task.kind.is_review() {
        return Ok(Some(format!(
            "options prepared for `{}` (review pause; human ruling required)",
            task.public_id()
        )));
    }
    let assessment = assess_pause(project, component, task, &identity)?;
    let note = match assessment.verdict {
        AssessmentVerdict::Human => format!(
            "options prepared for `{}` (human decision required: {})",
            task.public_id(),
            assessment.reason
        ),
        AssessmentVerdict::Remediable => {
            apply_remediation(project, component, task, &assessment)?;
            format!(
                "pause for `{}` remediated by architect guidance; task returned to pending",
                task.public_id()
            )
        }
        AssessmentVerdict::NotADecision => {
            apply_not_a_decision(project, component, task, &assessment)?;
            format!(
                "`{}` assessed as not a decision; converted to blocked",
                task.public_id()
            )
        }
    };
    Ok(Some(note))
}

/// Assesses one pause with the architect, once per capture
/// revision. A stored, authenticated assessment is reused; an
/// assessment whose remediation was already applied is returned
/// without re-issuing it.
fn assess_pause(
    project: &Path,
    component: &Path,
    task: &Task,
    identity: &str,
) -> Result<Assessment> {
    let context = engine::context_for(project, component)?;
    let path = context
        .component_dir
        .join(DIRECTORY)
        .join(format!("{identity}.assessment.json"));
    if let Some(text) = read_optional_file(&path)? {
        let stored: Assessment = strict_parse(&text)?;
        if stored.capture == identity
            && stored.task_id == task.id
            && stored.authentication_tag
                == assessment_tag(&stored, &engine::review_storage::secret(&context)?)
        {
            return Ok(stored);
        }
        return Err(decision_error("stored assessment does not authenticate"));
    }
    let input = engine::capture(project, component, Some(task.public_id()))?;
    let (mut brief, files) = intent_evidence(&context, &input)?;
    // The assessment must be decidable from the brief alone:
    // include the retained pause reason explicitly, and require
    // one strict one-shot verdict. Asking the architect to
    // locate evidence by guessed filenames (`PAUSED_TASK.json`,
    // `TASK_GRAPH.json`) burned dozens of evidence-lookup
    // rounds on missing paths; the evidence is supplied here,
    // in the brief, instead. The generated options are part of
    // the intent-evidence files, under `EVIDENCE_INDEX`.
    let paused = input.paused()?;
    brief["pause_reason"] = serde_json::json!(paused.blocked_reason.as_deref().unwrap_or(""));
    brief["evidence_index"] = serde_json::json!(
        files
            .get("EVIDENCE_INDEX")
            .map(String::as_str)
            .unwrap_or("")
    );
    brief["human_request"] = serde_json::json!(
        "Assess whether this pause is a genuine human decision, using the pause_reason and the evidence files in this brief as context; do not apply anything. Answer with exactly one JSON object and no further evidence requests: {\"verdict\": \"human\" | \"remediable\" | \"not-a-decision\", \"reason\": \"...\", \"guidance\": \"...\"}. Include guidance only for remediable."
    );
    let report = ask(&context, &task.id, "decision-assessment", brief, files)?;
    let parsed: serde_json::Value = strict_parse(&report)?;
    let verdict = match parsed.get("verdict").and_then(serde_json::Value::as_str) {
        Some("human") => AssessmentVerdict::Human,
        Some("remediable") => AssessmentVerdict::Remediable,
        Some("not-a-decision") => AssessmentVerdict::NotADecision,
        _ => {
            return Err(decision_error(
                "assessment verdict is not human, remediable, or not-a-decision",
            ));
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
    if reason.trim().is_empty() || reason.len() > 8192 {
        return Err(decision_error(
            "assessment reason must be meaningful and bounded",
        ));
    }
    if verdict == AssessmentVerdict::Remediable
        && (guidance.trim().is_empty() || guidance.len() > 8192)
    {
        return Err(decision_error(
            "remediable assessment requires bounded guidance",
        ));
    }
    if verdict != AssessmentVerdict::Remediable && !guidance.is_empty() {
        return Err(decision_error(
            "only a remediable assessment may carry guidance",
        ));
    }
    let mut assessment = Assessment {
        schema_version: 1,
        capture: identity.to_owned(),
        task_id: task.id.clone(),
        verdict,
        reason,
        guidance,
        applied: false,
        authentication_tag: String::new(),
    };
    assessment.authentication_tag =
        assessment_tag(&assessment, &engine::review_storage::secret(&context)?);
    let text = encode(&assessment)?;
    // Write through the same immutable-history path as options:
    // the first write wins; a second write for the same identity
    // must be byte-identical.
    let lock = TaskLock::for_context(
        &context,
        "decision-assessment",
        &Timestamp::now().map_err(|source| KvistError::TaskClock { source })?,
    )?;
    let result = (|| {
        lock.revalidate()?;
        engine::verify_input(&context, &input)?;
        match fs::symlink_metadata(&path) {
            Ok(_) => {
                if bounded_read(&path)? != text {
                    return Err(decision_error(
                        "assessment for this revision changed; refusing to overwrite",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                write_new_file_atomically(&path, &text)?;
            }
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect decision assessment",
                    path: path.clone(),
                    source,
                });
            }
        }
        Ok(())
    })();
    let released = lock.release();
    result?;
    released?;
    Ok(assessment)
}

fn assessment_tag(assessment: &Assessment, secret: &[u8]) -> String {
    hmac_sha256(
        secret,
        format!(
            "decision-assessment-v1\n{}\n{}\n{:?}\n{}\n{}\n{}",
            assessment.capture,
            assessment.task_id,
            assessment.verdict,
            assessment.reason,
            assessment.guidance,
            assessment.applied
        )
        .as_bytes(),
    )
}

/// Records remediation guidance durably, then returns the task to
/// `pending` so the next dispatch carries the guidance. The
/// assessment is marked applied so a re-pause on the same revision
/// never re-issues it.
fn apply_remediation(
    project: &Path,
    component: &Path,
    task: &Task,
    assessment: &Assessment,
) -> Result<()> {
    if assessment.applied {
        return Ok(());
    }
    let context = engine::context_for(project, component)?;
    let guidance_path = context
        .component_dir
        .join(DIRECTORY)
        .join(format!("{}.guidance.json", assessment.capture));
    let record = serde_json::json!({
        "schema_version": 1,
        "capture": assessment.capture,
        "task_id": assessment.task_id,
        "guidance": assessment.guidance,
        "reason": assessment.reason,
    });
    let text = encode(&record)?;
    match fs::symlink_metadata(&guidance_path) {
        Ok(_) => {
            if bounded_read(&guidance_path)? != text {
                return Err(decision_error(
                    "remediation guidance for this revision changed",
                ));
            }
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            write_new_file_atomically(&guidance_path, &text)?;
        }
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect remediation guidance",
                path: guidance_path.clone(),
                source,
            });
        }
    }
    transition_task_status(project, component, task, TaskStatus::Pending, None)?;
    mark_assessment_applied(project, component, assessment)
}

/// Converts a spurious pause to `blocked` with a recorded reason.
fn apply_not_a_decision(
    project: &Path,
    component: &Path,
    task: &Task,
    assessment: &Assessment,
) -> Result<()> {
    if assessment.applied {
        return Ok(());
    }
    let reason = format!(
        "assessed as not a decision: {}. No human ruling is required; inspect as a failure and recover or rerun.",
        assessment.reason
    );
    transition_task_status(project, component, task, TaskStatus::Blocked, Some(&reason))?;
    mark_assessment_applied(project, component, assessment)
}

fn mark_assessment_applied(
    project: &Path,
    component: &Path,
    assessment: &Assessment,
) -> Result<()> {
    let context = engine::context_for(project, component)?;
    let path = context
        .component_dir
        .join(DIRECTORY)
        .join(format!("{}.assessment.json", assessment.capture));
    let mut applied = assessment.clone();
    applied.applied = true;
    applied.authentication_tag =
        assessment_tag(&applied, &engine::review_storage::secret(&context)?);
    let text = encode(&applied)?;
    let lock = TaskLock::for_context(
        &context,
        "decision-assessment",
        &Timestamp::now().map_err(|source| KvistError::TaskClock { source })?,
    )?;
    let result: Result<()> = (|| {
        lock.revalidate()?;
        replace_file_atomically(&path, &text)?;
        Ok(())
    })();
    let released = lock.release();
    result?;
    released
}

/// Transitions one task under a fresh lock, used only by the
/// auto-preparation sweep (never while a run holds the lock).
fn transition_task_status(
    project: &Path,
    component: &Path,
    task: &Task,
    target: TaskStatus,
    reason: Option<&str>,
) -> Result<()> {
    let context = engine::context_for(project, component)?;
    let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let lock = TaskLock::for_context(&context, task.id.as_str(), &at)?;
    let result = transition_locked(&context, &lock, &task.id, target, reason, &at, None);
    let released = lock.release();
    result?;
    released
}

/// Generates (or reuses) the option catalog for one paused task
/// and persists it under the capture identity. Shared by the
/// `options` command and the auto-preparation sweep that runs
/// when a task pauses, so both produce byte-identical catalogs.
/// Returns the catalog, its encoded form, the rendered Markdown,
/// and the Markdown path.
fn generate_options(
    project: &Path,
    component: &Path,
    task: &str,
) -> Result<(Catalog, String, String, PathBuf)> {
    let input = engine::capture(project, component, Some(task))?;
    let context = engine::context_for(project, component)?;
    let identity = capture_id(&input)?;
    let name = format!("{identity}.options");
    let previous = read_optional_file(
        &context
            .component_dir
            .join(DIRECTORY)
            .join(format!("{name}.json")),
    )?;
    let task = input.paused()?;
    let current = previous
        .as_deref()
        .map(|text| current_catalog(&input, text))
        .transpose()?
        .flatten();
    let reuse = current.is_some();
    let catalog = if let Some(catalog) = current {
        catalog
    } else if let Some(alternatives) = deterministic_manifest_path_options(&context, task) {
        // A manifest `[[test]]` path proposal has one factually
        // correct answer (the registered host-suite path), so the
        // options are deterministic: no model call, no transport
        // failure, and the human still chooses and approves.
        Catalog {
            schema_version: 1,
            capture: identity.clone(),
            task_id: task.id.clone(),
            discussion: input.bindings["decision-discussion"].clone(),
            alternatives,
        }
    } else {
        let (mut brief, files) = intent_evidence(&context, &input)?;
        brief["human_request"] =
            serde_json::json!("Prepare substantive options for this decision; do not apply them.");
        let alternatives =
            strict_parse(&ask(&context, &task.id, "decision-options", brief, files)?)?;
        validate_alternatives(&alternatives)?;
        Catalog {
            schema_version: 1,
            capture: identity.clone(),
            task_id: task.id.clone(),
            discussion: input.bindings["decision-discussion"].clone(),
            alternatives,
        }
    };
    let mut markdown = format!(
        "# Decision alternatives\n\n{}\n\n",
        catalog.alternatives.summary
    );
    for option in &catalog.alternatives.options {
        markdown.push_str(&format!(
            "## {}: {}\n\n{}\n\n**Advisory recommendation:** {}\n\n",
            option.id, option.title, option.consequences, option.recommendation,
        ));
    }
    markdown.push_str(&instructions(component, task.public_id()));
    let text = match previous.as_deref() {
        Some(text) if reuse => text.to_owned(),
        before => {
            save_support(&context, &name, &catalog, &markdown, before, || {
                engine::verify_input(&context, &input)
            })?;
            encode(&catalog)?
        }
    };
    let path = context
        .component_dir
        .join(DIRECTORY)
        .join(format!("{name}.md"));
    Ok((catalog, text, markdown, path))
}

fn options(project: &Path, component: &Path, task: Option<&str>) -> Result<Output> {
    let input = engine::capture(project, component, task)?;
    let context = engine::context_for(project, component)?;
    let task = input.paused()?;
    let (catalog, text, markdown, path) = generate_options(project, component, task.public_id())?;
    let actions = engine::shortcuts::options(&context, &catalog, &text, task)?;
    let mut output = response(markdown, Some(path));
    output.actions = actions;
    output.details = Some(serde_json::json!({
        "task_id": task.public_id(), "alternatives": catalog.alternatives,
        "guidance": instructions(component, task.public_id()),
    }));
    Ok(output)
}

/// Deterministic options when the paused task's retained proposal
/// is a `[[test]]` path rewrite for the `kvist-contract` target:
/// the registration rule fixes one correct path, so the catalog
/// names it instead of asking a model to rediscover it. Returns
/// `None` for every other pause, leaving model advisory options in
/// place. Read-only: scans the component's retained proposals for
/// the most recent manifest-path proposal (bounded, symlink-free).
fn deterministic_manifest_path_options(
    context: &TaskContext,
    _task: &Task,
) -> Option<Alternatives> {
    let proposals = context.component_dir.join(".kvist/authoring/proposals");
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&proposals).ok()?.take(64) {
        let entry = entry.ok()?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json")
            && entry.file_type().is_ok_and(|kind| kind.is_file())
            && let Ok(metadata) = entry.metadata()
        {
            entries.push((metadata.modified().ok()?, path));
        }
    }
    entries.sort_by_key(|(modified, _)| *modified);
    let mut found = None;
    for (_, path) in entries.into_iter().rev().take(8) {
        let Ok(text) = crate::file_io::read_text_bounded(&path, 64 * 1024) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        let summary = value.get("summary").and_then(serde_json::Value::as_str)?;
        let patch = value.get("patch").and_then(serde_json::Value::as_str)?;
        // Only a pure `path` rewrite of the test target qualifies:
        // the diff's changed lines must be exactly one `-path =`
        // and one `+path =`. Dependency or version changes carry
        // other changed lines and still need model advisory options.
        let changed: Vec<&str> = patch
            .lines()
            .filter(|line| {
                (line.starts_with('-') && !line.starts_with("---"))
                    || (line.starts_with('+') && !line.starts_with("+++"))
            })
            .collect();
        if summary.contains("Cargo.toml")
            && changed.len() == 2
            && changed.iter().any(|line| line.starts_with("-path ="))
            && changed.iter().any(|line| line.starts_with("+path ="))
        {
            found = Some(());
            break;
        }
    }
    found?;
    // Recover the registered path from the current manifest.
    let manifest =
        crate::file_io::read_text_bounded(&context.component_dir.join("Cargo.toml"), 1 << 20)
            .ok()?;
    let manifest_value: toml::Value = toml::from_str(&manifest).ok()?;
    let registered = manifest_value
        .get("test")?
        .as_array()?
        .iter()
        .find(|target| target.get("name").and_then(toml::Value::as_str) == Some("kvist-contract"))
        .and_then(|target| target.get("path"))
        .and_then(toml::Value::as_str)?;
    Some(Alternatives {
        summary: format!(
            "The agent proposed rewriting the `kvist-contract` test target path. The registration rule fixes that path at `{registered}` (the host suite location); the agent's `tests/` view is a flat projection of it, not its host location."
        ),
        options: vec![
            Alternative {
                id: "keep-registered-path".to_owned(),
                title: format!("Keep the registered path `{registered}` and continue"),
                consequences: "The manifest is unchanged; the task resumes editing the suite through its flat `tests/` projection and the host registration stays valid.".to_owned(),
                recommendation: "Recommended: the registered path is the only one the suite registration accepts.".to_owned(),
            },
            Alternative {
                id: "redirect-with-guidance".to_owned(),
                title: "Reject the proposal and redirect the task".to_owned(),
                consequences: "The task resumes with your guidance instead of the manifest change; the suite registration is unchanged.".to_owned(),
                recommendation: "Use when the task needs a different direction, not just the manifest correction.".to_owned(),
            },
        ],
    })
}

struct RetainedProposal {
    summary: String,
    patch: String,
}

/// Most recent retained authoring proposal that carries a patch,
/// bounded and symlink-free. `None` when no proposal has a patch
/// (e.g. a review pause), so `show` stays as it was.
fn latest_proposal(component_dir: &Path) -> Option<RetainedProposal> {
    let proposals = component_dir.join(".kvist/authoring/proposals");
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(&proposals).ok()?.take(64) {
        let entry = entry.ok()?;
        let path = entry.path();
        if path.extension().is_some_and(|ext| ext == "json")
            && entry.file_type().is_ok_and(|kind| kind.is_file())
            && let Ok(metadata) = entry.metadata()
        {
            entries.push((metadata.modified().ok()?, path));
        }
    }
    entries.sort_by_key(|(modified, _)| *modified);
    for (_, path) in entries.into_iter().rev().take(8) {
        let Ok(text) = crate::file_io::read_text_bounded(&path, 64 * 1024) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
            continue;
        };
        if let (Some(summary), Some(patch)) = (
            value.get("summary").and_then(serde_json::Value::as_str),
            value.get("patch").and_then(serde_json::Value::as_str),
        ) {
            return Some(RetainedProposal {
                summary: summary.to_owned(),
                patch: patch.to_owned(),
            });
        }
    }
    None
}

fn current_catalog(input: &Capture, text: &str) -> Result<Option<Catalog>> {
    let catalog: Catalog = strict_parse(text)?;
    if catalog.schema_version != 1
        || catalog.capture != capture_id(input)?
        || catalog.task_id != input.paused()?.id
    {
        return Err(decision_error(
            "option catalog does not match the current decision revision",
        ));
    }
    validate_alternatives(&catalog.alternatives)?;
    Ok((input.bindings.get("decision-discussion") == Some(&catalog.discussion)).then_some(catalog))
}

fn discuss(project: &Path, component: &Path, task: Option<&str>, message: &str) -> Result<Output> {
    meaningful(message, "discussion question", 16 * 1024)?;
    let input = engine::capture(project, component, task)?;
    let context = engine::context_for(project, component)?;
    let identity = capture_id(&input)?;
    let task = input.paused()?;
    let name = format!("{identity}.discussion");
    let path = context
        .component_dir
        .join(DIRECTORY)
        .join(format!("{name}.json"));
    let previous = read_optional_file(&path)?;
    let mut conversation = previous
        .as_deref()
        .map(strict_parse::<Conversation>)
        .transpose()?
        .unwrap_or(Conversation {
            schema_version: 1,
            capture: identity.clone(),
            task_id: task.id.clone(),
            exchanges: Vec::new(),
        });
    validate_conversation(&conversation)?;
    if conversation.schema_version != 1
        || conversation.capture != identity
        || conversation.task_id != task.id
    {
        return Err(decision_error(
            "conversation does not match the frozen decision revision",
        ));
    }
    if conversation.exchanges.len() >= 32 {
        return Err(decision_error(
            "discussion reached 32 exchanges; prepare a plan or preserve this discussion and create a new decision revision. No history was truncated",
        ));
    }
    let (mut brief, files) = intent_evidence(&context, &input)?;
    brief["human_request"] = serde_json::json!(message);
    let answer = ask(&context, &task.id, "decision-discussion", brief, files)?;
    conversation.exchanges.push(Exchange {
        question: message.to_owned(),
        answer,
    });
    if encode(&conversation)?.len() > 512 * 1024 {
        return Err(decision_error(
            "discussion exceeds 512 KiB; no history was truncated or overwritten",
        ));
    }
    let mut markdown =
        "# Decision discussion (advisory)\n\nNo controlled project files have changed.\n\n"
            .to_owned();
    for (index, exchange) in conversation.exchanges.iter().enumerate() {
        markdown.push_str(&format!(
            "## Question {}\n\n{}\n\n### Agent answer\n\n{}\n\n",
            index + 1,
            exchange.question,
            exchange.answer,
        ));
    }
    markdown.push_str(&instructions(component, task.public_id()));
    let path = save_support(
        &context,
        &name,
        &conversation,
        &markdown,
        previous.as_deref(),
        || engine::verify_input(&context, &input),
    )?;
    // Display the decision inline: show the full discussion document rather
    // than only the latest answer plus a referral to an external file.
    let _ = conversation
        .exchanges
        .last()
        .ok_or_else(|| decision_error("missing recorded discussion answer"))?;
    let mut output = response(markdown, Some(path));
    output.details = Some(serde_json::json!({
        "task_id": task.public_id(), "exchanges": conversation.exchanges,
        "guidance": "The discussion is advisory. No controlled files changed.",
    }));
    Ok(output)
}

fn prepare(
    project: &Path,
    component: &Path,
    task: Option<&str>,
    mut selection: Selection,
    import: Option<&Path>,
    review_exception: Option<String>,
    catalog_pin: Option<String>,
) -> Result<Output> {
    if catalog_pin.is_some() && selection.option.is_none() {
        return Err(decision_error("a catalog pin requires an explicit option"));
    }
    let input = engine::capture(project, component, task)?;
    let task = input.paused()?;
    let context = engine::context_for(project, component)?;
    meaningful(&selection.guidance, "guidance", 16 * 1024).or_else(|error| {
        if selection.guidance.is_empty() {
            Ok(())
        } else {
            Err(error)
        }
    })?;
    let (mut brief, mut files) = intent_evidence(&context, &input)?;
    brief["human_request"] = serde_json::json!(selection.guidance);
    if let Some(id) = &selection.option {
        let path = context
            .component_dir
            .join(DIRECTORY)
            .join(format!("{}.options.json", capture_id(&input)?));
        let text = read_optional_file(&path)?.ok_or_else(|| decision_error("no current option catalog; run decision COMPONENT options first, or supply custom --guidance"))?;
        if let Some(expected) = &catalog_pin
            && expected != &digest(text.as_bytes())
        {
            return Err(decision_error(
                "pinned option response is stale; request current options; its number was not reassigned",
            ));
        }
        let catalog = current_catalog(&input, &text)?.ok_or_else(|| {
            decision_error("discussion changed; request current options before selecting a choice")
        })?;
        let option = catalog
            .alternatives
            .options
            .iter()
            .find(|option| &option.id == id)
            .ok_or_else(|| {
                decision_error("unknown option ID; inspect the current option Markdown")
            })?;
        let chosen = encode(option)?;
        selection.guidance = format!(
            "Selected substantive option:\n{chosen}\n\nAdditional human guidance:\n{}",
            selection.guidance
        );
        brief["selected_option_id"] = serde_json::json!(option.id);
        files.insert(
            "SELECTED_OPTION.json".into(),
            serde_json::to_string_pretty(option).map_err(json_error)?,
        );
    }
    brief["draft_schema"] = serde_json::json!({
        "schema_version":1,
        "rationale":"Explain the complete authorized effects and assumptions",
        "documents":{"REQUIREMENTS.md":"optional complete changed text", "CONTRACT.md":"optional complete changed text", "DESIGN.md":"optional complete changed text"},
        "document_edits":[{"path":"DESIGN.md","before":"exact unique excerpt from the supplied document","after":"replacement text"}],
        "tasks":[
            {"action":"add","task":{"id":"fix-implement-code","item":"fix","title":"One bounded change with white-box tests","description":"Name the local entry point, fixture setup and first assertion.","context":"Observed behavior and relevant constraints.","purpose":"Why the change matters.","expected_outcome":"Observable result and what stays unchanged.","kind":"implementation","depends_on":[],"requirements":["REQUIREMENTS.md#REQ-ID"]}},
            {"action":"add","task":{"id":"fix-contract-tests","item":"fix","title":"Verify the public contract","description":"Name the public invocation and input setup.","context":"Public fixture constraints.","purpose":"Independently check the promised behavior.","expected_outcome":"Observable public result for each named case.","kind":"contract-test","regression_tests":["module::checks_public_observable_behavior"],"required_read_paths":["tests/contract.rs"],"depends_on":["fix-implement-code"],"requirements":["REQUIREMENTS.md#REQ-ID"]}},
            {"action":"update","task":"same complete authored fields for an existing eligible task"},
            {"action":"retire","id":"uncompleted-task","reason":"explicit withdrawal reason"}
        ],
        "disposition":"resolve or withdraw; exactly one word, not both",
        "notes":"Do not include this `notes` key in your actual draft. Keep `documents: {}` and `document_edits: []` when no documents change. Each `{\"action\":\"add\",\"task\":{...}}` item in `tasks` closes with exactly TWO braces `}}`, never `}}}`. Added tasks precede the paused task, which must never be their prerequisite. Order implementation with white-box tests before independent public tests. Do not update downstream tasks that already depend on the paused task."
    });
    let draft: Draft = if let Some(path) = import {
        let bytes = bounded_read(path)?;
        strict_parse(&bytes)?
    } else {
        if selection.option.is_none() && selection.guidance.trim().is_empty() {
            return Err(decision_error(
                "planning requires --option, --guidance, or --import; no choice was inferred",
            ));
        }
        strict_parse(&ask(
            &context,
            &task.id,
            "decision-plan",
            brief.clone(),
            files.clone(),
        )?)?
    };
    let at = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let disposition = draft.disposition;
    progress("Validating the draft");
    let changes = engine::candidate_outputs(&context, &input, draft, &at)?;
    engine::verify_input(&context, &input)?;
    let review = match review_exception {
        Some(reason) => {
            meaningful(&reason, "intent-review exception", 8192)?;
            IntentReview {
                report: reason,
                exception: true,
            }
        }
        None => {
            brief
                .as_object_mut()
                .ok_or_else(|| decision_error("invalid intent evidence"))?
                .remove("draft_schema");
            for name in ["REQUIREMENTS.md", "CONTRACT.md", "DESIGN.md"] {
                if let Some(text) = changes.outputs.get(name) {
                    files.insert(name.to_owned(), text.clone());
                }
            }
            let queue = parse(&changes.outputs["TODOS.yaml"])
                .map_err(|error| decision_error(&error.to_string()))?;
            files.remove("TASK_GRAPH.json");
            files.insert(
                "TASK_PROJECTION".into(),
                super::review::readable_task_projection(&queue)?,
            );
            files.insert("PROPOSED_RATIONALE.md".into(), changes.rationale.clone());
            brief["candidate_disposition"] =
                serde_json::to_value(disposition).map_err(json_error)?;
            brief["note"] = serde_json::json!(
                "The local intent and task projection are the validated, materialized candidate."
            );
            IntentReview {
                report: ask(&context, &task.id, "decision-intent-review", brief, files)?,
                exception: false,
            }
        }
    };
    let plan =
        engine::prepare_changes(project, input, changes, selection, review, disposition, at)?;
    let path = plan_markdown(project, component, &plan.id)?;
    let actions = engine::shortcuts::plan(&context, &plan)?;
    let decision_text = staged_summary(&plan, &path)?;
    Ok(Output {
        message: decision_text,
        markdown_path: Some(path),
        plan_id: Some(plan.id),
        approval: Some(plan.approval),
        actions,
        details: None,
    })
}

fn staged_summary(plan: &Plan, path: &Path) -> Result<String> {
    use crate::presentation::{fence, literal};
    use std::fmt::Write as _;

    let task = plan.input.paused()?;
    let after =
        parse(&plan.outputs["TODOS.yaml"]).map_err(|error| decision_error(&error.to_string()))?;
    let before = plan
        .input
        .queue
        .tasks
        .iter()
        .map(|task| (&task.id, task))
        .collect::<BTreeMap<_, _>>();
    let mut detail = String::new();
    for candidate in &after.tasks {
        match before.get(&candidate.id) {
            None => writeln!(
                detail,
                "- **Add** `{}` ({}): {}",
                candidate.id,
                candidate.phase_label(),
                literal(&candidate.title)
            ),
            Some(prior) if prior.status != candidate.status => writeln!(
                detail,
                "- **Change state** `{}`: {} to {}.",
                candidate.id,
                status_name(prior.status),
                status_name(candidate.status)
            ),
            Some(prior) if *prior != candidate => writeln!(
                detail,
                "- **Update** `{}`: {}.",
                candidate.id,
                literal(&candidate.title)
            ),
            _ => continue,
        }
        .map_err(|error| decision_error(&error.to_string()))?;
    }
    for retired in &plan.retired {
        writeln!(
            detail,
            "- **Retire** `{}`: {}.",
            retired.id,
            literal(&plan.retirement_reasons[&retired.id])
        )
        .map_err(|error| decision_error(&error.to_string()))?;
    }
    for name in plan.outputs.keys().filter(|name| *name != "TODOS.yaml") {
        writeln!(detail, "- **Edit** `{name}`.")
            .map_err(|error| decision_error(&error.to_string()))?;
    }
    Ok(format!(
        "# Decision staged: {}\n\n**Phase:** {}  \n**State:** pending approval; no controlled files changed.\n\n\
         ## Proposed effects\n\n{detail}\n**Rationale:** {}\n\n## {}\n\n{}\n\n\
         **Exact before/after preview:** `{}`\n\nInspect the complete preview before approving. Approval authorizes only these intent or scheduling changes, not execution results or compliance.",
        task.public_id(),
        task.phase_label(),
        literal(&plan.rationale),
        if plan.review.exception {
            "Review exception"
        } else {
            "Advisory review"
        },
        fence(&plan.review.report, "text"),
        path.display(),
    ))
}

fn intent_evidence(
    context: &TaskContext,
    input: &Capture,
) -> Result<(serde_json::Value, BTreeMap<String, String>)> {
    let task = input.paused()?;
    let mut documents = planning::allowed_documents(context, input, &input.files)?;
    let mut retained = BTreeMap::new();
    let mut total = documents.values().map(String::len).sum::<usize>();
    let mut entries = 0;
    for directory in [
        ".kvist/attention",
        ".kvist/continuous-reviews",
        ".kvist/authoring/proposals",
    ] {
        let path = context.component_dir.join(directory);
        match fs::symlink_metadata(&path) {
            Ok(metadata) if metadata.is_dir() && !is_link_like(&metadata) => {}
            Ok(_) => {
                return Err(decision_error(
                    "decision evidence directory must be a real non-link directory",
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect decision evidence directory",
                    path,
                    source,
                });
            }
        }
        for entry in fs::read_dir(&path).map_err(|source| KvistError::Io {
            operation: "read decision evidence directory",
            path: path.clone(),
            source,
        })? {
            let entry = entry.map_err(|source| KvistError::Io {
                operation: "read decision evidence entry",
                path: path.clone(),
                source,
            })?;
            entries += 1;
            if entries > 8192 {
                return Err(decision_error(
                    "decision evidence exceeds 8192 directory entries",
                ));
            }
            let name = entry.file_name().to_string_lossy().into_owned();
            if (name.starts_with(&task.id) || directory == ".kvist/authoring/proposals")
                && name.ends_with(".md")
            {
                let text = bounded_read(&entry.path())?;
                total += text.len();
                if total > MAX_TOTAL {
                    return Err(decision_error(
                        "decision evidence exceeds 8 MiB; no input was truncated",
                    ));
                }
                retained.insert(format!("{directory}/{name}"), text);
            }
        }
    }
    let tasks = input
        .queue
        .tasks
        .iter()
        .map(|task| {
            serde_json::json!({
                "id":task.id,"title":task.title,"kind":task.kind,"status":task.status,
                "depends_on":task.depends_on,"requirements":task.requirements,
            })
        })
        .collect::<Vec<_>>();
    let conversation_path = context
        .component_dir
        .join(DIRECTORY)
        .join(format!("{}.discussion.json", capture_id(input)?));
    let conversation = read_support::<Conversation>(&conversation_path)?;
    if let Some(conversation) = &conversation {
        validate_conversation(conversation)?;
    }
    if let Some(conversation) = &conversation
        && (conversation.schema_version != 1
            || conversation.capture != capture_id(input)?
            || conversation.task_id != task.id)
    {
        return Err(decision_error(
            "discussion input has a mismatched decision identity",
        ));
    }
    if !retained.is_empty() {
        let index = retained.keys().cloned().collect::<Vec<_>>().join("\n");
        documents.append(&mut retained);
        documents.insert("EVIDENCE_INDEX".into(), index);
    }
    if let Some(conversation) = conversation {
        use std::fmt::Write as _;
        let mut discussion = String::new();
        for exchange in conversation.exchanges {
            writeln!(
                discussion,
                "## Question\n{}\n\n## Advisory answer\n{}\n",
                exchange.question, exchange.answer
            )
            .map_err(|error| decision_error(&error.to_string()))?;
        }
        documents.insert("DISCUSSION.md".into(), discussion);
    }
    documents.insert(
        "TASK_GRAPH.json".into(),
        serde_json::to_string_pretty(&tasks).map_err(json_error)?,
    );
    documents.insert(
        "PAUSED_TASK.json".into(),
        serde_json::to_string_pretty(task).map_err(json_error)?,
    );
    if documents.values().map(String::len).sum::<usize>() > MAX_TOTAL {
        return Err(decision_error(
            "decision evidence snapshot exceeds 8 MiB; no input was truncated",
        ));
    }
    Ok((
        serde_json::json!({
            "schema_version":1,"task_id":task.id,"component":context.component_path,
            "boundary":"Proposal/discussion only; do not claim source or compliance approval.",
        }),
        documents,
    ))
}

/// Architect session: project-wide read-only inspection, no token
/// budget, and queue operations returned for host validation.
/// Returns the report text and the proposed queue operations.
pub(super) fn ask_architect(
    context: &TaskContext,
    task_id: &str,
    phase: &'static str,
    brief: serde_json::Value,
    files: BTreeMap<String, String>,
) -> Result<(String, Vec<crate::agent::review::QueueOperation>)> {
    progress(match phase {
        "decision-task-refinement" => "Preparing recovery guidance",
        _ => "Preparing architect guidance",
    });
    let configuration = crate::config::load(&context.project_dir)?;
    let redactions = evidence_redactions(&configuration);
    let profile = configuration
        .agent
        .execution_role(crate::config::Role::Architect);
    let mut session = crate::agent::review::ReviewSession::decision(
        &profile,
        &context.component_dir,
        task_id,
        redactions,
    )?;
    // The architect gets the whole project source tree, intent and
    // queues directly; staged public-API HTML is only added by callers
    // that can run the sandboxed rustdoc stage (review execution).
    let mut evidence = ReviewEvidence::new(files).with_architect(&context.project_dir);
    let outcome = session.request_architect(phase, brief, &mut evidence);
    session.finish(
        if outcome.is_ok() {
            "completed"
        } else {
            "failed"
        },
        outcome.as_ref().err(),
    )?;
    outcome.map(|report| (report.report, report.queue_operations))
}

pub(super) fn ask(
    context: &TaskContext,
    task_id: &str,
    phase: &'static str,
    brief: serde_json::Value,
    files: BTreeMap<String, String>,
) -> Result<String> {
    progress(match phase {
        "decision-options" => "Preparing current alternatives",
        "decision-assessment" => "Assessing whether this pause needs a human",
        "decision-discussion" => "Preparing an advisory answer",
        "decision-plan" | "decision-queue-plan" => "Drafting the proposed changes",
        "decision-intent-review" => "Reviewing the validated candidate",
        "decision-task-refinement" => "Preparing recovery guidance",
        "blocked-triage" => "Triaging blocked tasks",
        _ => "Preparing decision support",
    });
    let configuration = crate::config::load(&context.project_dir)?;
    let redactions = evidence_redactions(&configuration);
    let profile = configuration
        .agent
        .execution_role(crate::config::Role::Architect);
    let mut session = crate::agent::review::ReviewSession::decision(
        &profile,
        &context.component_dir,
        task_id,
        redactions,
    )?;
    // Every architect decision phase gets the same project-wide
    // read-only inspection as refinement: drafting plans, options,
    // and queue plans from excerpts alone is how cross-component
    // dependencies and cycles get missed. Queue operations are only
    // accepted from refinement; other phases still inspect freely.
    let mut evidence = ReviewEvidence::new(files).with_architect(&context.project_dir);
    let outcome = session.request_architect(phase, brief, &mut evidence);
    session.finish(
        if outcome.is_ok() {
            "completed"
        } else {
            "failed"
        },
        outcome.as_ref().err(),
    )?;
    outcome.map(|report| report.report)
}

fn progress(stage: &str) {
    crate::workspace_feed::boundary(serde_json::json!({
        "type":"workspace_decision_stage", "data":stage,
    }));
}

fn capture_id(input: &Capture) -> Result<String> {
    let mut input = input.clone();
    input.bindings.remove("decision-options");
    input.bindings.remove("decision-discussion");
    Ok(format!(
        "decision-{}",
        digest(encode(&input)?.as_bytes()).trim_start_matches("sha256:")
    ))
}

fn plan_markdown(project: &Path, component: &Path, id: &str) -> Result<PathBuf> {
    Ok(engine::context_for(project, component)?
        .component_dir
        .join(DIRECTORY)
        .join(format!("{id}.md")))
}

fn validate_alternatives(value: &Alternatives) -> Result<()> {
    meaningful(&value.summary, "option summary", 8192)?;
    if value.options.is_empty() || value.options.len() > 32 {
        return Err(decision_error(
            "a decision catalog must contain 1 to 32 substantive alternatives",
        ));
    }
    let mut ids = BTreeSet::new();
    for option in &value.options {
        if option.id.is_empty()
            || option.id.len() > 128
            || !option
                .id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
            || !ids.insert(&option.id)
        {
            return Err(decision_error(
                "option IDs must be distinct bounded ASCII identifiers",
            ));
        }
        meaningful(&option.title, "option title", 1024)?;
        meaningful(&option.consequences, "option consequences", 8192)?;
        meaningful(&option.recommendation, "option recommendation", 8192)?;
    }
    Ok(())
}

fn validate_conversation(value: &Conversation) -> Result<()> {
    if value.schema_version != 1 || value.exchanges.len() > 64 || encode(value)?.len() > 512 * 1024
    {
        return Err(decision_error(
            "discussion must be version 1, at most 64 exchanges and 512 KiB; no history was truncated",
        ));
    }
    for exchange in &value.exchanges {
        meaningful(&exchange.question, "recorded question", 16 * 1024)?;
        meaningful(&exchange.answer, "recorded answer", 65536)?;
    }
    Ok(())
}
fn meaningful(text: &str, field: &str, limit: usize) -> Result<()> {
    if text.trim().is_empty() || text.len() > limit {
        return Err(decision_error(&format!(
            "{field} must contain meaningful text within {limit} bytes"
        )));
    }
    Ok(())
}

fn quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Emit a value as a shell token: unquoted when it is a safe, whitespace-free
/// token (no metacharacters, not empty, not dash-prefixed), quoted otherwise.
/// Component and task names are required to be whitespace-free, so quoting is
/// unnecessary in practice; the quoted fallback keeps any legacy or unusual
/// name safe without changing its value.
pub(crate) fn shell_token(value: &str) -> String {
    let safe = !value.is_empty()
        && !value.starts_with('-')
        && value.chars().all(|ch| {
            !ch.is_whitespace()
                && !matches!(
                    ch,
                    '\'' | '"'
                        | '\\'
                        | '$'
                        | '`'
                        | ';'
                        | '|'
                        | '&'
                        | '<'
                        | '>'
                        | '('
                        | ')'
                        | '{'
                        | '}'
                        | '*'
                        | '?'
                        | '['
                        | ']'
                        | '~'
                        | '!'
                        | '#'
                        | '^'
                )
        });
    if safe { value.to_owned() } else { quote(value) }
}

pub(crate) fn component_argument(component: &Path) -> String {
    let text = component.to_string_lossy();
    let mut command =
        <Action as clap::Subcommand>::augment_subcommands(clap::Command::new("decision"));
    command.build();
    if text.starts_with('-')
        || command
            .get_subcommands()
            .any(|command| command.get_name() == text)
    {
        shell_token(&format!("./{text}"))
    } else {
        shell_token(&text)
    }
}
fn encode<T: Serialize>(value: &T) -> Result<String> {
    serde_json::to_string_pretty(value).map_err(json_error)
}

fn json_error(error: serde_json::Error) -> KvistError {
    decision_error(&format!("invalid decision JSON: {error}"))
}

fn decision_error(reason: &str) -> KvistError {
    KvistError::AgentEvidenceFailed {
        reason: format!("decision support: {reason}"),
    }
}

fn strict_parse<T: for<'a> Deserialize<'a>>(text: &str) -> Result<T> {
    if text.len() > MAX_FILE as usize {
        return Err(decision_error("decision response/draft exceeds 1 MiB"));
    }
    serde_json::from_str(text).map_err(|error| {
        let preview: String = text
            .chars()
            .take(200)
            .flat_map(|ch| {
                if ch.is_control() {
                    ch.escape_default().collect::<Vec<_>>()
                } else {
                    vec![ch]
                }
            })
            .collect();
        decision_error(&format!(
            "invalid decision JSON: {error} (received {} bytes, preview: `{preview}`)",
            text.len()
        ))
    })
}

pub(super) fn bounded_read(path: &Path) -> Result<String> {
    let metadata = fs::symlink_metadata(path).map_err(|source| KvistError::Io {
        operation: "inspect bounded decision file",
        path: path.to_path_buf(),
        source,
    })?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if metadata.nlink() != 1 {
            return Err(decision_error("decision input must not be hard-linked"));
        }
    }
    let bytes = read_bounded_regular_file(path, &metadata, MAX_FILE)?;
    String::from_utf8(bytes).map_err(|_| decision_error("decision files must contain UTF-8"))
}

fn read_support<T: for<'a> Deserialize<'a>>(path: &Path) -> Result<Option<T>> {
    read_optional_file(path)?
        .as_deref()
        .map(strict_parse)
        .transpose()
}

fn read_optional_file(path: &Path) -> Result<Option<String>> {
    match fs::symlink_metadata(path) {
        Ok(_) => bounded_read(path).map(Some),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(KvistError::Io {
            operation: "inspect decision support record",
            path: path.to_path_buf(),
            source,
        }),
    }
}

fn save_support<T: Serialize>(
    context: &TaskContext,
    name: &str,
    record: &T,
    markdown: &str,
    previous: Option<&str>,
    check_current: impl FnOnce() -> Result<()>,
) -> Result<PathBuf> {
    let bytes = encode(record)?;
    if bytes.len() > MAX_FILE as usize || markdown.len() > MAX_FILE as usize {
        return Err(decision_error(
            "decision support record exceeds 1 MiB; no history was truncated",
        ));
    }
    let now = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
    let lock = TaskLock::for_context(context, "decision-support", &now)?;
    ensure_no_pending(&context.component_dir)?;
    check_current()?;
    continuous::checked_directory(&context.component_dir.join(".kvist"))?;
    let directory = context.component_dir.join(DIRECTORY);
    continuous::checked_directory(&directory)?;
    if read_optional_file(&directory.join(format!("{name}.json")))?.as_deref() != previous {
        return Err(decision_error(
            "discussion/options changed during inference; repeat after inspecting the current conversation. No history was overwritten",
        ));
    }
    let identity = digest(bytes.as_bytes());
    for (extension, text) in [("json", bytes.as_str()), ("md", markdown)] {
        let history = directory.join(format!(
            "{name}.{}.{}",
            identity.trim_start_matches("sha256:"),
            extension
        ));
        match fs::symlink_metadata(&history) {
            Ok(_) => {
                if bounded_read(&history)? != text {
                    return Err(decision_error(
                        "decision history differs from its immutable identity",
                    ));
                }
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                write_new_file_atomically(&history, text)?
            }
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect decision history",
                    path: history,
                    source,
                });
            }
        }
        let latest = directory.join(format!("{name}.{extension}"));
        match fs::symlink_metadata(&latest) {
            Ok(_) => {
                bounded_read(&latest)?;
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(source) => {
                return Err(KvistError::Io {
                    operation: "inspect decision alias",
                    path: latest,
                    source,
                });
            }
        }
        replace_file_atomically(&latest, text)?;
    }
    lock.release()?;
    Ok(directory.join(format!("{name}.md")))
}
