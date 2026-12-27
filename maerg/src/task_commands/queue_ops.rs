//! Host-validated `TODOS.yaml` operations proposed by the architect.
//!
//! The architect never edits a queue file directly. It proposes typed
//! operations; this module applies them one at a time, re-parses and
//! re-validates the whole queue after each, and writes only through the
//! digest-checked atomic replace used by every other queue mutation.
//! A rejected operation leaves the queue byte-identical.
//!
//! The rules are deliberately narrow so the architect does not need to
//! reason about YAML structure: it names a component, a task ID, and a
//! full or partial task definition. All other invariants (unique IDs,
//! acyclic earlier-only dependencies, delivery-phase ordering, timestamps,
//! status transitions) are enforced by the existing queue validator.

use std::collections::BTreeSet;

use serde::Deserialize;
use serde_json::Value;

use super::*;
use crate::agent::review::QueueOperation;
use crate::task_queue::{Task, TaskKind, TaskStatus, TaskTimestamps};

const MAX_OPERATIONS: usize = 32;
const MAX_TEXT: usize = 8192;

/// Applies architect-proposed queue operations, each validated in full.
/// Returns a human-readable record of what changed. Fails closed: the
/// first invalid operation aborts the batch and no queue is modified.
pub(super) fn apply_architect_operations(
    project_dir: &Path,
    operations: &[QueueOperation],
) -> Result<Vec<String>> {
    if operations.is_empty() {
        return Ok(Vec::new());
    }
    if operations.len() > MAX_OPERATIONS {
        return Err(KvistError::TaskQueueUnavailable {
            path: PathBuf::from("."),
            reason: format!(
                "architect proposed {} queue operations; at most {MAX_OPERATIONS} are accepted",
                operations.len()
            ),
        });
    }
    let mut results = Vec::new();
    // Group by component so each queue is read, mutated, validated and
    // written once per batch, under its own lock.
    let mut components: Vec<String> = Vec::new();
    for operation in operations {
        if !components.contains(&operation.component) {
            components.push(operation.component.clone());
        }
    }
    for component in &components {
        let context = validate_continuous_context(project_dir, Path::new(component))?;
        let timestamp = Timestamp::now().map_err(|source| KvistError::TaskClock { source })?;
        let lock = TaskLock::for_context(&context, &format!("architect-queue-ops"), &timestamp)?;
        let result = (|| -> Result<Vec<String>> {
            let (mut queue, queue_digest) = read_queue_snapshot(&context.component_dir)?;
            let mut notes = Vec::new();
            for operation in operations.iter().filter(|op| &op.component == component) {
                apply_one(&mut queue, operation, &timestamp, &mut notes)?;
            }
            // Project-wide dependency check against the current state
            // of every other queue, so a cross-component dependency
            // that would create a cycle (or point at nothing) is
            // rejected before anything is written.
            validate_cross_component_dependencies(project_dir, component, &queue)?;
            let serialized =
                serialize(&queue).map_err(|error| KvistError::TaskQueueUnavailable {
                    path: context.component_dir.join("TODOS.yaml"),
                    reason: format!("architect queue edit produced an invalid queue: {error}"),
                })?;
            lock.revalidate()?;
            replace_queue_if_unchanged(
                &context.component_dir.join("TODOS.yaml"),
                &serialized,
                &queue_digest,
            )?;
            Ok(notes)
        })();
        results.extend(result?);
    }
    Ok(results)
}

/// Loads every component's queue from disk, substitutes the mutated
/// queue for `component`, and validates the whole project graph
/// (existence + acyclicity). Unreadable queues are skipped here: the
/// per-component `parse` already validated the mutated queue, and a
/// broken sibling queue is reported by its own read paths, not by
/// blocking unrelated edits.
fn validate_cross_component_dependencies(
    project_dir: &Path,
    component: &str,
    mutated: &TaskQueue,
) -> Result<()> {
    let inspection = crate::project_state::inspect_artifacts(project_dir)?;
    let component_root = inspection
        .component_root
        .unwrap_or_else(|| PathBuf::from("."));
    let mut queues: crate::task_queue::ProjectQueues = BTreeMap::new();
    for entry in &inspection.components {
        let key = entry.path.to_string_lossy().into_owned();
        if key == component {
            queues.insert(key, mutated.clone());
            continue;
        }
        let directory = project_dir.join(&component_root).join(&entry.path);
        if let Ok(queue) = read_queue(&directory) {
            queues.insert(key, queue);
        }
    }
    crate::task_queue::validate_project_dependencies(&queues).map_err(|error| {
        KvistError::TaskQueueUnavailable {
            path: PathBuf::from("."),
            reason: format!(
                "queue edit rejected: {error}. Split the involved tasks so each part \
                 depends only on earlier parts; do not create circular dependency chains."
            ),
        }
    })?;
    Ok(())
}

fn apply_one(
    queue: &mut TaskQueue,
    operation: &QueueOperation,
    timestamp: &Timestamp,
    notes: &mut Vec<String>,
) -> Result<()> {
    let error = |reason: String| KvistError::TaskQueueUnavailable {
        path: PathBuf::from("."),
        reason,
    };
    match operation.op.as_str() {
        "add" => {
            let task = parse_new_task(operation.task.as_ref(), timestamp)
                .ok_or_else(|| error("`add` requires a complete `task` definition".into()))?;
            let task_id = task.id.clone();
            insert_task(queue, task, operation.after.as_deref())?;
            notes.push(format!(
                "added task `{task_id}` to `{}`",
                operation.component
            ));
        }
        "replace" => {
            let id = operation
                .task_id
                .as_deref()
                .ok_or_else(|| error("`replace` requires `task_id`".into()))?;
            let index = queue
                .tasks
                .iter()
                .position(|task| task.id == id)
                .ok_or_else(|| {
                    error(format!(
                        "`replace` target `{id}` not found in `{}`",
                        operation.component
                    ))
                })?;
            let task = parse_new_task(operation.task.as_ref(), timestamp)
                .ok_or_else(|| error("`replace` requires a complete `task` definition".into()))?;
            if task.id != id {
                return Err(error("`replace` must keep the same task `id`".into()));
            }
            queue.tasks[index] = task;
            notes.push(format!("replaced task `{id}` in `{}`", operation.component));
        }
        "update" => {
            let id = operation
                .task_id
                .as_deref()
                .ok_or_else(|| error("`update` requires `task_id`".into()))?;
            let Some(patch) = operation.task.as_ref() else {
                return Err(error("`update` requires a `task` patch".into()));
            };
            let index = queue
                .tasks
                .iter()
                .position(|task| task.id == id)
                .ok_or_else(|| {
                    error(format!(
                        "`update` target `{id}` not found in `{}`",
                        operation.component
                    ))
                })?;
            apply_patch(&mut queue.tasks[index], patch, timestamp)?;
            notes.push(format!("updated task `{id}` in `{}`", operation.component));
        }
        "remove" => {
            let id = operation
                .task_id
                .as_deref()
                .ok_or_else(|| error("`remove` requires `task_id`".into()))?;
            let Some(index) = queue.tasks.iter().position(|task| task.id == id) else {
                return Err(error(format!(
                    "`remove` target `{id}` not found in `{}`",
                    operation.component
                )));
            };
            if queue.tasks[index].status == TaskStatus::Completed {
                return Err(error(format!(
                    "refusing to remove completed task `{id}`; completed work is durable evidence"
                )));
            }
            if queue
                .tasks
                .iter()
                .any(|task| task.depends_on.iter().any(|dep| dep == id))
            {
                return Err(error(format!(
                    "refusing to remove `{id}`: other tasks depend on it"
                )));
            }
            queue.tasks.remove(index);
            notes.push(format!(
                "removed task `{id}` from `{}`",
                operation.component
            ));
        }
        "depend" => {
            // Dedicated dependency management: set `task.depends_on`
            // from the operation's `task.depends_on` array (local IDs
            // and/or `component/task-id` cross-component references).
            let id = operation
                .task_id
                .as_deref()
                .ok_or_else(|| error("`depend` requires `task_id`".into()))?;
            let Some(patch) = operation.task.as_ref() else {
                return Err(error(
                    "`depend` requires `task` with a `depends_on` array".into(),
                ));
            };
            let index = queue
                .tasks
                .iter()
                .position(|task| task.id == id)
                .ok_or_else(|| {
                    error(format!(
                        "`depend` target `{id}` not found in `{}`",
                        operation.component
                    ))
                })?;
            apply_patch(
                &mut queue.tasks[index],
                &serde_json::json!({ "depends_on": patch.get("depends_on").cloned().unwrap_or(serde_json::Value::Null) }),
                timestamp,
            )?;
            notes.push(format!(
                "set dependencies of `{id}` in `{}`",
                operation.component
            ));
        }
        "undepend" => {
            // Remove one dependency entry (local or `component/task-id`)
            // from a task, by exact string.
            let id = operation
                .task_id
                .as_deref()
                .ok_or_else(|| error("`undepend` requires `task_id`".into()))?;
            let Some(after) = operation.after.as_deref() else {
                return Err(error(
                    "`undepend` requires `after` naming the dependency entry to remove".into(),
                ));
            };
            let index = queue
                .tasks
                .iter()
                .position(|task| task.id == id)
                .ok_or_else(|| {
                    error(format!(
                        "`undepend` target `{id}` not found in `{}`",
                        operation.component
                    ))
                })?;
            let task = &mut queue.tasks[index];
            if !task.depends_on.iter().any(|dep| dep == after) {
                return Err(error(format!("task `{id}` does not depend on `{after}`")));
            }
            task.depends_on.retain(|dep| dep != after);
            task.timestamps.updated_at = timestamp.clone();
            notes.push(format!(
                "removed dependency `{after}` from `{id}` in `{}`",
                operation.component
            ));
        }
        other => {
            return Err(error(format!(
                "unknown queue operation `{other}`; use add, update, remove, replace, depend, or undepend"
            )));
        }
    }
    // Validate the whole queue after every single operation so a bad
    // intermediate state can never be persisted.
    crate::task_queue::validate(queue).map_err(|queue_error| {
        error(format!(
            "queue operation `{}` on `{}` produced an invalid queue: {queue_error}",
            operation.op, operation.component
        ))
    })?;
    Ok(())
}

fn insert_task(queue: &mut TaskQueue, task: Task, after: Option<&str>) -> Result<()> {
    if queue.tasks.iter().any(|existing| existing.id == task.id) {
        return Err(KvistError::TaskQueueUnavailable {
            path: PathBuf::from("."),
            reason: format!("task `{}` already exists in this queue", task.id),
        });
    }
    let index = match after {
        Some(after) => queue
            .tasks
            .iter()
            .position(|existing| existing.id == after)
            .map(|position| position + 1)
            .ok_or_else(|| KvistError::TaskQueueUnavailable {
                path: PathBuf::from("."),
                reason: format!("`after` task `{after}` not found in this queue"),
            })?,
        None => queue.tasks.len(),
    };
    queue.tasks.insert(index, task);
    Ok(())
}

/// Content-only draft the architect supplies for `add`/`replace`.
/// Lifecycle state is not part of the draft at all: the host mints
/// `pending` status and timestamps, so a proposal cannot smuggle in a
/// completed, in-progress, blocked, or recovered task.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TaskDraft {
    id: String,
    #[serde(default)]
    item: Option<String>,
    title: String,
    description: String,
    context: String,
    purpose: String,
    expected_outcome: String,
    #[serde(default)]
    regression_tests: Vec<String>,
    #[serde(default)]
    required_read_paths: Vec<String>,
    kind: TaskKind,
    #[serde(default)]
    depends_on: Vec<String>,
    #[serde(default)]
    requirements: Vec<String>,
}

fn parse_new_task(value: Option<&Value>, timestamp: &Timestamp) -> Option<Task> {
    let draft: TaskDraft = serde_json::from_value(value?.clone()).ok()?;
    let text = |value: &str| !value.trim().is_empty() && value.len() <= MAX_TEXT;
    if draft.id.is_empty()
        || draft.id.len() > 64
        || !draft
            .id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        || draft
            .item
            .as_deref()
            .is_some_and(|item| item.is_empty() || item.len() > 64)
        || !text(&draft.title)
        || !text(&draft.description)
        || !text(&draft.context)
        || !text(&draft.purpose)
        || !text(&draft.expected_outcome)
    {
        return None;
    }
    let mut task = Task {
        id: draft.id,
        item: draft.item,
        title: draft.title,
        description: draft.description,
        context: draft.context,
        purpose: draft.purpose,
        expected_outcome: draft.expected_outcome,
        regression_tests: draft.regression_tests,
        required_read_paths: draft.required_read_paths,
        kind: draft.kind,
        status: TaskStatus::Pending,
        depends_on: draft.depends_on,
        requirements: draft.requirements,
        timestamps: TaskTimestamps {
            created_at: timestamp.clone(),
            updated_at: timestamp.clone(),
            completed_at: None,
            recovered: false,
        },
        blocked_reason: None,
        recovery_state: None,
        acceptance_id: None,
        disposition: None,
    };
    // Canonicalize set lists the same way repair does.
    task.depends_on.sort();
    task.depends_on.dedup();
    task.requirements.sort();
    task.requirements.dedup();
    task.regression_tests.sort();
    task.regression_tests.dedup();
    task.required_read_paths.sort();
    task.required_read_paths.dedup();
    Some(task)
}

/// Applies a partial field patch to an existing task. Identity, kind,
/// status, timestamps and recovery state are never patchable: use
/// `replace` for a full rewrite, and `kvist task transition` for status.
fn apply_patch(task: &mut Task, patch: &Value, timestamp: &Timestamp) -> Result<()> {
    let error = |reason: String| KvistError::TaskQueueUnavailable {
        path: PathBuf::from("."),
        reason,
    };
    let object = patch
        .as_object()
        .ok_or_else(|| error("`update` patch must be a JSON object".into()))?;
    let forbidden: BTreeSet<&str> = [
        "id",
        "item",
        "kind",
        "status",
        "timestamps",
        "blocked_reason",
        "recovery_state",
        "acceptance_id",
        "disposition",
    ]
    .into_iter()
    .collect();
    for key in object.keys() {
        if forbidden.contains(key.as_str()) {
            return Err(error(format!(
                "`update` may not change `{key}`; use `replace` for a full definition"
            )));
        }
    }
    let text_field = |value: &Value| -> Option<String> {
        let text = value.as_str()?;
        (!text.trim().is_empty() && text.len() <= MAX_TEXT).then(|| text.to_owned())
    };
    let list_field = |value: &Value| -> Option<Vec<String>> {
        let list = value.as_array()?;
        let mut items: Vec<String> = list
            .iter()
            .map(|entry| entry.as_str().map(str::to_owned))
            .collect::<Option<Vec<_>>>()?;
        items.sort();
        items.dedup();
        Some(items)
    };
    if let Some(value) = object.get("title") {
        task.title = text_field(value)
            .ok_or_else(|| error("`title` must be bounded nonblank text".into()))?;
    }
    if let Some(value) = object.get("description") {
        task.description = text_field(value)
            .ok_or_else(|| error("`description` must be bounded nonblank text".into()))?;
    }
    if let Some(value) = object.get("context") {
        task.context = text_field(value)
            .ok_or_else(|| error("`context` must be bounded nonblank text".into()))?;
    }
    if let Some(value) = object.get("purpose") {
        task.purpose = text_field(value)
            .ok_or_else(|| error("`purpose` must be bounded nonblank text".into()))?;
    }
    if let Some(value) = object.get("expected_outcome") {
        task.expected_outcome = text_field(value)
            .ok_or_else(|| error("`expected_outcome` must be bounded nonblank text".into()))?;
    }
    if let Some(value) = object.get("depends_on") {
        task.depends_on = list_field(value)
            .ok_or_else(|| error("`depends_on` must be an array of task IDs".into()))?;
    }
    if let Some(value) = object.get("requirements") {
        task.requirements = list_field(value)
            .ok_or_else(|| error("`requirements` must be an array of locators".into()))?;
    }
    if let Some(value) = object.get("regression_tests") {
        task.regression_tests = list_field(value)
            .ok_or_else(|| error("`regression_tests` must be an array of test names".into()))?;
    }
    if let Some(value) = object.get("required_read_paths") {
        task.required_read_paths = list_field(value)
            .ok_or_else(|| error("`required_read_paths` must be an array of paths".into()))?;
    }
    task.timestamps.updated_at = timestamp.clone();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::task_queue::parse;
    use serde_json::json;

    const BASE: &str = r#"schema_version: 1
component:
  requirements_revision: "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
  contract_revision: "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"
  design_revision: "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc"
  parent_contract: null
  revalidation:
    state: current
    checked_at: "2026-01-01T00:00:00Z"
    stale_since: null
    causes: []
tasks:
  - id: first
    title: First
    description: Do first.
    context: Why first.
    purpose: Value first.
    expected_outcome: First done.
    kind: implementation
    status: pending
    depends_on: []
    requirements:
      - "REQUIREMENTS.md#one"
    timestamps:
      created_at: "2026-01-01T00:00:00Z"
      updated_at: "2026-01-01T00:00:00Z"
      completed_at: null
    blocked_reason: null
    recovery_state: null
"#;

    fn ts() -> Timestamp {
        Timestamp::now().unwrap()
    }

    #[test]
    fn add_inserts_after_and_forces_pending() {
        let mut queue = parse(BASE).unwrap();
        let op = QueueOperation {
            op: "add".into(),
            component: "skott".into(),
            task_id: None,
            after: Some("first".into()),
            task: Some(json!({
                "id": "second", "title": "Second", "description": "Do second.",
                "context": "Why second.", "purpose": "Value second.",
                "expected_outcome": "Second done.", "kind": "contract-test",
                "regression_tests": ["contract_second"],
                "depends_on": ["first"],
                "requirements": ["CONTRACT.md#two"]
            })),
        };
        let mut notes = Vec::new();
        apply_one(&mut queue, &op, &ts(), &mut notes).unwrap();
        assert_eq!(queue.tasks.len(), 2);
        assert_eq!(queue.tasks[1].id, "second");
        assert_eq!(queue.tasks[1].status, TaskStatus::Pending);
        assert!(notes[0].contains("second"));
    }

    #[test]
    fn depend_sets_local_and_cross_component_dependencies() {
        let mut queue = parse(BASE).unwrap();
        let op = QueueOperation {
            op: "depend".into(),
            component: "skott".into(),
            task_id: Some("first".into()),
            after: None,
            task: Some(json!({"depends_on": ["sav/feature", "galla/runtime"]})),
        };
        let mut notes = Vec::new();
        apply_one(&mut queue, &op, &ts(), &mut notes).unwrap();
        assert_eq!(
            queue.tasks[0].depends_on,
            vec!["galla/runtime".to_owned(), "sav/feature".to_owned()]
        );
        let undepend = QueueOperation {
            op: "undepend".into(),
            component: "skott".into(),
            task_id: Some("first".into()),
            after: Some("sav/feature".into()),
            task: None,
        };
        apply_one(&mut queue, &undepend, &ts(), &mut notes).unwrap();
        assert_eq!(queue.tasks[0].depends_on, vec!["galla/runtime".to_owned()]);
        assert!(apply_one(&mut queue, &undepend, &ts(), &mut notes).is_err());
    }

    #[test]
    fn depend_rejects_a_local_cycle_via_validation() {
        let mut queue = parse(BASE).unwrap();
        // Adding a second task that depends on `first`, then making
        // `first` depend on it, must fail validation (local cycle /
        // later-declared dependency).
        let op = QueueOperation {
            op: "add".into(),
            component: "skott".into(),
            task_id: None,
            after: None,
            task: Some(json!({
                "id": "second", "title": "Second", "description": "Do second.",
                "context": "Why second.", "purpose": "Value second.",
                "expected_outcome": "Second done.", "kind": "test",
                "depends_on": ["first"], "requirements": ["REQUIREMENTS.md#two"]
            })),
        };
        let mut notes = Vec::new();
        apply_one(&mut queue, &op, &ts(), &mut notes).unwrap();
        let back = QueueOperation {
            op: "depend".into(),
            component: "skott".into(),
            task_id: Some("first".into()),
            after: None,
            task: Some(json!({"depends_on": ["second"]})),
        };
        assert!(apply_one(&mut queue, &back, &ts(), &mut notes).is_err());
    }

    #[test]
    fn update_rejects_identity_and_status_changes() {
        let mut queue = parse(BASE).unwrap();
        let op = QueueOperation {
            op: "update".into(),
            component: "skott".into(),
            task_id: Some("first".into()),
            after: None,
            task: Some(json!({"status": "completed"})),
        };
        let mut notes = Vec::new();
        assert!(apply_one(&mut queue, &op, &ts(), &mut notes).is_err());
        assert_eq!(queue.tasks[0].status, TaskStatus::Pending);
    }

    #[test]
    fn remove_refuses_depended_on_tasks() {
        let mut queue = parse(BASE).unwrap();
        let op = QueueOperation {
            op: "add".into(),
            component: "skott".into(),
            task_id: None,
            after: None,
            task: Some(json!({
                "id": "second", "title": "Second", "description": "Do second.",
                "context": "Why second.", "purpose": "Value second.",
                "expected_outcome": "Second done.", "kind": "test",
                "depends_on": ["first"], "requirements": ["REQUIREMENTS.md#two"]
            })),
        };
        let mut notes = Vec::new();
        apply_one(&mut queue, &op, &ts(), &mut notes).unwrap();
        let remove = QueueOperation {
            op: "remove".into(),
            component: "skott".into(),
            task_id: Some("first".into()),
            after: None,
            task: None,
        };
        assert!(apply_one(&mut queue, &remove, &ts(), &mut notes).is_err());
        assert_eq!(queue.tasks.len(), 2);
    }

    #[test]
    fn unknown_dependency_is_rejected_by_validation() {
        let mut queue = parse(BASE).unwrap();
        let op = QueueOperation {
            op: "update".into(),
            component: "skott".into(),
            task_id: Some("first".into()),
            after: None,
            task: Some(json!({"depends_on": ["missing"]})),
        };
        let mut notes = Vec::new();
        assert!(apply_one(&mut queue, &op, &ts(), &mut notes).is_err());
    }
}
