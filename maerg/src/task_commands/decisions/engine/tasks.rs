use super::*;
use crate::task_queue::{RevalidationState, TaskTimestamps};

pub(in crate::task_commands::decisions) struct Changes {
    pub outputs: BTreeMap<String, String>,
    pub retired: Vec<Task>,
    pub retirement_reasons: BTreeMap<String, String>,
    pub rationale: String,
}

pub(in crate::task_commands::decisions) fn outputs(
    context: &TaskContext,
    input: &Capture,
    draft: Draft,
    at: &Timestamp,
) -> Result<Changes> {
    if draft.schema_version != 1 || draft.rationale.trim().is_empty() {
        return Err(fail(
            &context.component_dir,
            "draft requires schema_version 1 and a nonblank rationale",
        ));
    }
    bounded(&encode(&draft)?, Path::new("draft"))?;
    let documents = documents::materialize(&input.files, draft.documents, draft.document_edits)?;
    let mut queue = input.queue.clone();
    let paused = input.paused()?;
    let selected = queue
        .tasks
        .iter()
        .position(|task| task.id == paused.id)
        .ok_or_else(|| fail(&context.component_dir, "selected task disappeared"))?;
    let mut seen = BTreeSet::new();
    let mut additions = Vec::new();
    let mut retirements = BTreeMap::new();
    for edit in draft.tasks {
        let id = match &edit {
            TaskEdit::Add { task } | TaskEdit::Update { task } => &task.id,
            TaskEdit::Retire { id, .. } => id,
        };
        if !seen.insert(id.clone()) {
            return Err(fail(
                &context.component_dir,
                format!("duplicate/conflicting edit for `{id}`"),
            ));
        }
        match edit {
            TaskEdit::Add { task } => {
                if queue.tasks.iter().any(|existing| existing.id == task.id) {
                    return Err(fail(
                        &context.component_dir,
                        format!("added task `{}` already exists", task.id),
                    ));
                }
                additions.push(new_task(task, at));
            }
            TaskEdit::Update { task } => {
                let existing = queue
                    .tasks
                    .iter_mut()
                    .find(|existing| existing.id == task.id)
                    .ok_or_else(|| {
                        fail(
                            &context.component_dir,
                            format!("unknown updated task `{}`", task.id),
                        )
                    })?;
                editable(existing, &paused.id, &context.component_dir)?;
                if task.item.is_some() && task.item != existing.item {
                    return Err(fail(
                        &context.component_dir,
                        "cannot change an existing task's public identity",
                    ));
                }
                authored(existing, task);
                existing.timestamps.updated_at = at.clone();
            }
            TaskEdit::Retire { id, reason } => {
                let task = queue
                    .tasks
                    .iter()
                    .find(|task| task.id == id)
                    .ok_or_else(|| {
                        fail(
                            &context.component_dir,
                            format!("unknown retired task `{id}`"),
                        )
                    })?;
                if task.recovery_state.is_some()
                    || matches!(task.status, TaskStatus::Completed | TaskStatus::InProgress)
                    || reason.trim().is_empty()
                    || reason.len() > 4096
                {
                    return Err(fail(
                        &context.component_dir,
                        "retirement requires an uncompleted, non-live, non-fenced task and a bounded explicit reason",
                    ));
                }
                retirements.insert(id, reason);
            }
        }
    }
    let mut retired = Vec::new();
    let mut after_paused = Vec::new();
    match draft.disposition {
        Disposition::Resolve => {
            if !retirements.is_empty() {
                return Err(fail(
                    &context.component_dir,
                    "resolve cannot retire work; use an explicit withdraw disposition",
                ));
            }
            if paused.item.is_some() && additions.iter().any(|phase| phase.item.is_none()) {
                return Err(fail(
                    &context.component_dir,
                    "remediation phases must share an explicit public task ID",
                ));
            }
            if paused.kind == TaskKind::ContractTest
                && contract_gate::has_hold(context, paused)?
                && !crate::config::load(&context.project_dir)?
                    .task_run
                    .uses_detached()
            {
                // The pinned suite must be reverified before a new test author
                // can edit it. Only the corrective implementation precedes it.
                let (implementation, later): (Vec<_>, Vec<_>) = additions
                    .into_iter()
                    .partition(|task| task.kind == TaskKind::Implementation);
                additions = implementation;
                after_paused = later;
                for task in &mut after_paused {
                    if task.kind == TaskKind::ContractTest {
                        task.depends_on.push(paused.id.clone());
                        task.depends_on.sort();
                        task.depends_on.dedup();
                    }
                }
            }
            let task = &mut queue.tasks[selected];
            task.status = TaskStatus::Pending;
            task.blocked_reason = None;
            task.timestamps.updated_at = at.clone();
            task.timestamps.completed_at = None;
            for added in &additions {
                task.depends_on.push(added.id.clone());
            }
            task.depends_on.sort();
            task.depends_on.dedup();
        }
        Disposition::Withdraw => {
            let mut closure = BTreeSet::from([paused.id.clone()]);
            loop {
                let previous = closure.len();
                for task in &input.queue.tasks {
                    if task.depends_on.iter().any(|id| closure.contains(id)) {
                        closure.insert(task.id.clone());
                    }
                }
                if closure.len() == previous {
                    break;
                }
            }
            if closure != retirements.keys().cloned().collect() {
                return Err(fail(
                    &context.component_dir,
                    "withdraw must explicitly retire the selected task and its entire affected dependant closure, and no unrelated tasks",
                ));
            }
            for task in &input.queue.tasks {
                if closure.contains(&task.id) {
                    retired.push(task.clone());
                }
            }
        }
    }
    queue.tasks.splice(selected + 1..selected + 1, after_paused);
    queue.tasks.splice(selected..selected, additions);
    queue
        .tasks
        .retain(|task| !retirements.contains_key(&task.id));
    let outputs = controlled_outputs(context, input, queue, documents, at)?;
    Ok(Changes {
        outputs,
        retired,
        retirement_reasons: retirements,
        rationale: draft.rationale,
    })
}

pub(in crate::task_commands::decisions) fn queue_changes(
    context: &TaskContext,
    input: &Capture,
    draft: super::super::planning::QueueDraft,
    at: &Timestamp,
) -> Result<Changes> {
    let documents = documents::materialize(&input.files, BTreeMap::new(), draft.document_edits)?;
    let mut queue = input.queue.clone();
    let definitions = super::super::planning::definitions(context, input, &documents, draft.items)?;
    queue
        .tasks
        .extend(definitions.into_iter().map(|task| new_task(task, at)));
    if crate::config::CommitFrequency::Item
        == crate::config::load(&context.project_dir)?.task_run.commit
        && continuous::item_groups(&input.queue.tasks).is_ok()
    {
        continuous::item_groups(&queue.tasks)?;
    }
    let outputs = controlled_outputs(context, input, queue, documents, at)?;
    Ok(Changes {
        outputs,
        retired: Vec::new(),
        retirement_reasons: BTreeMap::new(),
        rationale: draft.rationale,
    })
}

fn controlled_outputs(
    context: &TaskContext,
    input: &Capture,
    mut queue: TaskQueue,
    mut documents: BTreeMap<String, String>,
    at: &Timestamp,
) -> Result<BTreeMap<String, String>> {
    queue.component.requirements_revision = digest(documents["REQUIREMENTS.md"].as_bytes());
    queue.component.contract_revision = digest(documents["CONTRACT.md"].as_bytes());
    queue.component.design_revision = digest(documents["DESIGN.md"].as_bytes());
    queue.component.parent_contract = capture::parent(context)?;
    queue.component.revalidation.state = RevalidationState::Current;
    queue.component.revalidation.checked_at = at.clone();
    queue.component.revalidation.stale_since = None;
    queue.component.revalidation.causes.clear();
    // Project-wide dependency check: a plan that introduces a
    // cross-component dependency cycle (or an unknown target) is
    // refused here, before anything is staged, exactly as queue
    // operations are. Split the involved tasks until the graph is
    // acyclic.
    {
        let inspection = crate::project_state::inspect_artifacts(&context.project_dir)?;
        let component_root = inspection
            .component_root
            .unwrap_or_else(|| PathBuf::from("."));
        let mut queues: crate::task_queue::ProjectQueues = BTreeMap::new();
        for entry in &inspection.components {
            let key = entry.path.to_string_lossy().into_owned();
            if key == context.component_path.to_string_lossy().into_owned() {
                queues.insert(key, queue.clone());
                continue;
            }
            let directory = context.project_dir.join(&component_root).join(&entry.path);
            if let Ok(sibling) = crate::task_commands::read_queue(&directory) {
                queues.insert(key, sibling);
            }
        }
        crate::task_queue::validate_project_dependencies(&queues).map_err(|error| {
            fail(
                &context.component_dir.join("TODOS.yaml"),
                format!(
                    "plan introduces an invalid cross-component dependency: {error}. \
                     Split the involved tasks so each part depends only on earlier parts."
                ),
            )
        })?;
    }
    let text = serialize(&queue)
        .map_err(|error| fail(&context.component_dir.join("TODOS.yaml"), error.to_string()))?;
    bounded(&text, Path::new("TODOS.yaml"))?;
    documents.insert("TODOS.yaml".to_owned(), text);
    documents.retain(|name, text| input.files.get(name) != Some(text));
    Ok(documents)
}

fn editable(task: &Task, selected: &str, path: &Path) -> Result<()> {
    if task.recovery_state.is_some()
        || !(task.status == TaskStatus::Pending
            || task.id == selected
                && matches!(
                    task.status,
                    TaskStatus::Blocked | TaskStatus::AwaitingDecision
                ))
    {
        return Err(fail(
            path,
            format!(
                "cannot update completed, live, fenced or unrelated paused task `{}`",
                task.id
            ),
        ));
    }
    Ok(())
}

fn authored(existing: &mut Task, definition: TaskDefinition) {
    existing.title = definition.title;
    existing.description = definition.description;
    existing.context = definition.context;
    existing.purpose = definition.purpose;
    existing.expected_outcome = definition.expected_outcome;
    if let Some(mut tests) = definition.regression_tests {
        tests.sort();
        existing.regression_tests = tests;
    }
    if let Some(mut paths) = definition.required_read_paths {
        paths.sort();
        existing.required_read_paths = paths;
    }
    existing.kind = definition.kind;
    existing.depends_on = definition.depends_on;
    existing.depends_on.sort();
    existing.depends_on.dedup();
    existing.requirements = definition.requirements;
    existing.requirements.sort();
    existing.requirements.dedup();
}

fn new_task(definition: TaskDefinition, at: &Timestamp) -> Task {
    let mut task = Task {
        id: definition.id.clone(),
        item: definition.item.clone(),
        title: String::new(),
        description: String::new(),
        context: String::new(),
        purpose: String::new(),
        expected_outcome: String::new(),
        regression_tests: Vec::new(),
        required_read_paths: Vec::new(),
        kind: definition.kind,
        status: TaskStatus::Pending,
        depends_on: Vec::new(),
        requirements: Vec::new(),
        timestamps: TaskTimestamps {
            created_at: at.clone(),
            updated_at: at.clone(),
            completed_at: None,
            recovered: false,
        },
        blocked_reason: None,
        recovery_state: None,
        acceptance_id: None,
        disposition: None,
    };
    authored(&mut task, definition);
    task
}
