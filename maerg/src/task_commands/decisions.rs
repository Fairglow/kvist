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
const MAX_FILE: u64 = 1024 * 1024;
const MAX_TOTAL: usize = 8 * 1024 * 1024;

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
    alternatives: Alternatives,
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
            eprintln!("Response {number}: {}", response.command);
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
            }
        }
        action => action,
    };
    match action {
        Action::Actions => {
            let actions = engine::shortcuts::discover(&context)?;
            let mut output = response(engine::shortcuts::markdown(component, &actions), None);
            output.actions = actions;
            Ok(output)
        }
        Action::Show { task_id } => show(project_dir, component, task_id.as_deref()),
        Action::Options { task } => options(project_dir, component, task.as_deref()),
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
            let mut message = format!(
                "Applied exact decision plan `{}`. Intent/scheduling accepted; implementation and findings are not approved. No Git commit was created.",
                plan.id
            );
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
    }
}

/// Loads authenticated response numbers for completion without writes or inference.
pub fn response_actions(project: &Path, component: &Path) -> Result<Vec<ResponseAction>> {
    engine::shortcuts::list(&engine::context_for(project, component)?)
}

fn show(project_dir: &Path, component: &Path, task_id: Option<&str>) -> Result<Output> {
    let context = engine::context_for(project_dir, component)?;
    let queue = read_queue(&context.component_dir)?;
    let paused = crate::task_queue::current_phases(&queue.tasks)
        .into_iter()
        .filter(|task| {
            matches!(
                task.status,
                TaskStatus::Blocked | TaskStatus::AwaitingDecision
            )
        })
        .collect::<Vec<_>>();
    if task_id.is_none() && paused.len() != 1 {
        let list = paused
            .iter()
            .map(|task| {
                format!(
                    "- `{}` ({}): {}",
                    task.public_id(),
                    crate::task_queue::visible_status(task, status_name(task.status)),
                    task.blocked_reason
                        .as_deref()
                        .unwrap_or("No reason recorded.")
                )
            })
            .collect::<Vec<_>>()
            .join("\n");
        return Ok(response(
            format!(
                "# Decisions and blockers\n\n{list}\n\n{} paused task(s). Inspect one with `kvist decision {} show TASK_ID`.\nDecision history and any interrupted transaction: `{}`.",
                paused.len(),
                component_argument(component),
                context.component_dir.join(DIRECTORY).display(),
            ),
            None,
        ));
    }
    let task = match task_id {
        Some(id) => crate::task_queue::current_phase(&queue.tasks, id),
        None => paused.first().copied(),
    }.ok_or_else(|| decision_error("the requested task does not exist; inspect retained decision history for withdrawn work"))?;
    let evidence = context
        .component_dir
        .join(".kvist/attention")
        .join(format!("{}.md", task.id));
    let mut message = format!(
        "# Decision: {}\n\n{}\n\nState: `{}`.\n\n{}\n\n{}",
        task.title,
        task.description,
        crate::task_queue::visible_status(task, status_name(task.status)),
        task.blocked_reason
            .as_deref()
            .unwrap_or("No current pause reason."),
        instructions(component, task.public_id()),
    );
    let evidence = match fs::symlink_metadata(&evidence) {
        Ok(_) => {
            // Display the retained human guidance inline instead of referring
            // to the external attention document.
            let guidance = bounded_read(&evidence)?;
            message.push_str(&format!("\n\n## Retained human guidance\n\n{guidance}"));
            Some(evidence)
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => None,
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect decision guidance",
                path: evidence,
                source,
            });
        }
    };
    let mut actions = engine::shortcuts::list_for_task(&context, task.public_id())?;
    if task.status == TaskStatus::AwaitingDecision && actions.is_empty() {
        if let Err(error) = options(project_dir, component, Some(task.public_id())) {
            tracing::warn!(
                task_id = %task.id,
                %error,
                "could not auto-generate decision options during decision show; falling back to existing state"
            );
        } else {
            actions = engine::shortcuts::list_for_task(&context, task.public_id())?;
        }
    }
    message.push_str(&support_index(&context, &task.id)?);
    message.push_str(&engine::shortcuts::markdown(component, &actions));
    let mut output = response(message, evidence);
    output.actions = actions;
    Ok(output)
}

fn support_index(context: &TaskContext, task: &str) -> Result<String> {
    let directory = context.component_dir.join(DIRECTORY);
    match fs::symlink_metadata(&directory) {
        Ok(metadata) if metadata.is_dir() && !is_link_like(&metadata) => {}
        Ok(_) => {
            return Err(decision_error(
                "decision workspace must be a real non-link directory",
            ));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        Err(source) => {
            return Err(KvistError::Io {
                operation: "inspect decision workspace",
                path: directory,
                source,
            });
        }
    }
    let mut links = Vec::new();
    let mut total = 0;
    for (index, entry) in fs::read_dir(&directory)
        .map_err(|source| KvistError::Io {
            operation: "list decision workspace",
            path: directory.clone(),
            source,
        })?
        .enumerate()
    {
        if index >= 4096 {
            return Err(decision_error("decision workspace exceeds 4096 entries"));
        }
        let entry = entry.map_err(|source| KvistError::Io {
            operation: "read decision workspace entry",
            path: directory.clone(),
            source,
        })?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_catalog = name.ends_with(".options.json");
        if !is_catalog && !name.ends_with(".discussion.json") {
            continue;
        }
        let text = bounded_read(&entry.path())?;
        total += text.len();
        if total > MAX_TOTAL {
            return Err(decision_error(
                "decision workspace inspection exceeds 8 MiB",
            ));
        }
        let belongs = if is_catalog {
            let catalog: Catalog = strict_parse(&text)?;
            if catalog.schema_version != 1 {
                return Err(decision_error("unsupported option catalog version"));
            }
            catalog.task_id == task
        } else {
            let conversation: Conversation = strict_parse(&text)?;
            if conversation.schema_version != 1 {
                return Err(decision_error("unsupported discussion version"));
            }
            conversation.task_id == task
        };
        if belongs {
            links.push(entry.path().with_extension("md"));
        }
    }
    links.sort();
    if links.is_empty() {
        return Ok(String::new());
    }
    Ok(format!(
        "\n\n## Retained options and discussion\n\nThese are captured historical revisions; planning validates the current revision.\n\n{}",
        links
            .iter()
            .map(|path| format!("- `{}`", path.display()))
            .collect::<Vec<_>>()
            .join("\n")
    ))
}

fn instructions(component: &Path, task: &str) -> String {
    let component = component_argument(component);
    let task = shell_token(task);
    format!(
        "## Discuss, choose, redirect or withdraw\n\n\
         - Ask/clarify: `kvist decision {component} discuss 'Your question' --task {task}`.\n\
         - Get stable options: `kvist decision {component} options --task {task}`.\n\
         - Stage a choice: `kvist decision {component} plan --task {task} --option OPTION_ID [--guidance 'Additional direction']`.\n\
         - Reject/redirect: `kvist decision {component} plan --task {task} --guidance 'Reject the suggestions; instead ...'`.\n\
         - Dismiss and retry: preview `kvist recover {component} task {task}` and use its exact approval. \
         This returns the task to pending without inference or file rollback; unchanged evidence may cause the same pause.\n\
         - Withdraw: request an explicit withdrawal plan with reasons and the entire dependent closure; this never marks work completed.\n\
         - Manual/offline: `kvist decision {component} plan --task {task} --import draft.json --review-exception 'My explicit intent-review exception'`.\n\n\
         Planning changes nothing controlled. Inspect the generated Markdown and exact JSON plan; \
         use its printed `apply PLAN_ID --approve SHA256 [--continue]` command only after choosing its complete effects. \
         Approval acknowledges advisory findings or the recorded exception, not compliance. \
         Failed/unknown attempts must be recovered before planning. Do not edit TODOS.yaml or delete execution evidence."
    )
}

fn options(project: &Path, component: &Path, task: Option<&str>) -> Result<Output> {
    let input = engine::capture(project, component, task)?;
    let context = engine::context_for(project, component)?;
    let identity = capture_id(&input)?;
    let name = format!("{identity}.options");
    let previous = read_optional_file(
        &context
            .component_dir
            .join(DIRECTORY)
            .join(format!("{name}.json")),
    )?;
    let (mut brief, files) = intent_evidence(&context, &input)?;
    brief["human_request"] =
        serde_json::json!("Prepare substantive options for this decision; do not apply them.");
    let task = input.paused()?;
    let report = ask(&context, &task.id, "decision-options", brief, files)?;
    let alternatives: Alternatives = strict_parse(&report)?;
    validate_alternatives(&alternatives)?;
    let catalog = Catalog {
        schema_version: 1,
        capture: identity.clone(),
        task_id: task.id.clone(),
        alternatives,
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
    let path = save_support(&context, &name, &catalog, &markdown, previous.as_deref())?;
    let actions = engine::shortcuts::options(&context, &catalog, &encode(&catalog)?, task)?;
    let mut output = response(
        format!(
            "{markdown}\n\n{}",
            engine::shortcuts::markdown(component, &actions)
        ),
        Some(path),
    );
    output.actions = actions;
    Ok(output)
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
    if encode(&conversation)?.len() > 256 * 1024 {
        return Err(decision_error(
            "discussion exceeds 256 KiB; no history was truncated or overwritten",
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
    )?;
    // Display the decision inline: show the full discussion document rather
    // than only the latest answer plus a referral to an external file.
    let _ = conversation
        .exchanges
        .last()
        .ok_or_else(|| decision_error("missing recorded discussion answer"))?;
    Ok(response(
        format!("{markdown}\n\nNo controlled files changed."),
        Some(path),
    ))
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
        let catalog: Catalog = strict_parse(&text)?;
        if catalog.schema_version != 1
            || catalog.capture != capture_id(&input)?
            || catalog.task_id != task.id
        {
            return Err(decision_error(
                "option catalog is stale or has an unsupported version",
            ));
        }
        validate_alternatives(&catalog.alternatives)?;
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
            let mut view = serde_json::to_value(&draft).map_err(json_error)?;
            view["documents"] = serde_json::to_value(
                draft
                    .documents
                    .keys()
                    .map(|name| format!("candidate/{name}"))
                    .collect::<Vec<_>>(),
            )
            .map_err(json_error)?;
            files.insert(
                "PROPOSED_DRAFT.json".into(),
                serde_json::to_string_pretty(&view).map_err(json_error)?,
            );
            for (name, text) in &draft.documents {
                if matches!(
                    name.as_str(),
                    "REQUIREMENTS.md" | "CONTRACT.md" | "DESIGN.md"
                ) {
                    files.insert(format!("candidate/{name}"), text.clone());
                }
            }
            IntentReview {
                report: ask(&context, &task.id, "decision-intent-review", brief, files)?,
                exception: false,
            }
        }
    };
    let plan = engine::prepare(project, input, draft, selection, review)?;
    let path = plan_markdown(project, component, &plan.id)?;
    let actions = engine::shortcuts::plan(&context, &plan).map_err(|error| decision_error(
        &format!("Plan retained at `{}` but numbered response publication failed: {error}. Use the exact command: kvist decision {} apply {} --approve {}",
            path.display(), component_argument(component), quote(&plan.id), quote(&plan.approval))))?;
    // Display the decision inline: read the retained plan Markdown back so the
    // shell shows the exact staged effects, not a referral to an external file.
    let decision_text = bounded_read(&path)?;
    Ok(Output {
        message: format!(
            "Staged a decision plan; no controlled files changed.\n\n{decision_text}\n\nUse a numbered approval response below; no hash copying is needed. Approval acknowledges the recorded intent-review findings/exception, not implementation compliance.",
        ) + &engine::shortcuts::markdown(component, &actions),
        markdown_path: Some(path),
        plan_id: Some(plan.id),
        approval: Some(plan.approval),
        actions,
    })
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
            if entries > 4096 {
                return Err(decision_error(
                    "decision evidence exceeds 4096 directory entries",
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

pub(super) fn ask(
    context: &TaskContext,
    task_id: &str,
    phase: &'static str,
    brief: serde_json::Value,
    files: BTreeMap<String, String>,
) -> Result<String> {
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
    let outcome = session.request_advisory(phase, brief, &ReviewEvidence::new(files));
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
    if value.schema_version != 1 || value.exchanges.len() > 32 || encode(value)?.len() > 256 * 1024
    {
        return Err(decision_error(
            "discussion must be version 1, at most 32 exchanges and 256 KiB; no history was truncated",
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
