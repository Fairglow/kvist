//! Recovery candidates never bypass the execution queue validator.

use std::collections::{BTreeMap, BTreeSet};

use serde::Deserialize;
use serde_yaml::Value;

use crate::artifacts::TODO_QUEUE_VERSION;
use crate::task_queue::{
    self, ComponentState, Revalidation, RevalidationState, StalenessCause, StalenessCauseKind,
    Task, TaskKind, TaskQueue, TaskStatus, TaskTimestamps, Timestamp,
};

pub(super) struct Candidate {
    pub contents: String,
    pub reasons: Vec<String>,
}

pub(super) fn unaccepted_component() -> ComponentState {
    let zero = format!("sha256:{}", "0".repeat(64));
    ComponentState {
        requirements_revision: zero.clone(),
        contract_revision: zero.clone(),
        design_revision: zero.clone(),
        parent_contract: None,
        revalidation: Revalidation {
            state: RevalidationState::Stale,
            checked_at: Timestamp::default_instant(),
            stale_since: Some(Timestamp::default_instant()),
            causes: vec![StalenessCause {
                kind: StalenessCauseKind::ComponentRequirementsRevisionChanged,
                path: "recovery:unaccepted-draft (synthetic sentinel, not observed intent)"
                    .to_owned(),
                expected_revision: zero,
                observed_revision: format!("sha256:{}", "1".repeat(64)),
            }],
        },
    }
}

pub(super) fn empty_queue() -> std::result::Result<String, String> {
    task_queue::serialize(&TaskQueue {
        schema_version: TODO_QUEUE_VERSION,
        component: unaccepted_component(),
        tasks: Vec::new(),
    })
    .map_err(|error| error.to_string())
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawQueue {
    schema_version: u32,
    component: Option<Value>,
    tasks: Value,
}

fn read_queue(contents: &str) -> std::result::Result<(Option<Value>, Vec<Value>), String> {
    let value: Value = serde_yaml::from_str(contents).map_err(|error| error.to_string())?;
    if !value.is_mapping() {
        return Err("queue must be a YAML mapping".to_owned());
    }
    let raw: RawQueue = serde_yaml::from_value(value).map_err(|error| error.to_string())?;
    if raw.schema_version != TODO_QUEUE_VERSION {
        return Err(format!(
            "unsupported queue schema version {}",
            raw.schema_version
        ));
    }
    let Value::Sequence(tasks) = raw.tasks else {
        return Err("tasks must be an explicit YAML sequence".to_owned());
    };
    for (index, entry) in tasks.iter().enumerate() {
        if !entry.is_mapping() {
            return Err(format!("task entry {} must be a YAML mapping", index + 1));
        }
        let label = entry["id"].as_str().unwrap_or("<missing ID>");
        if !entry["recovery_state"].is_null() {
            return Err(format!(
                "task entry {} (`{label}`) is fenced; use `kvist task recover` when evidence permits",
                index + 1
            ));
        }
        let status: TaskStatus =
            serde_yaml::from_value(entry["status"].clone()).map_err(|error| {
                format!(
                    "task entry {} (`{label}`) has unreadable status: {error}",
                    index + 1
                )
            })?;
        if status == TaskStatus::InProgress {
            return Err(format!(
                "task entry {} (`{label}`) is active; use `kvist task recover` when evidence permits",
                index + 1
            ));
        }
    }
    Ok((raw.component, tasks))
}

#[derive(Deserialize, PartialEq, Eq)]
pub(super) struct TaskDefinition {
    item: Option<String>,
    kind: TaskKind,
    depends_on: BTreeSet<String>,
    requirements: BTreeSet<String>,
    regression_tests: Option<BTreeSet<String>>,
    required_read_paths: Option<BTreeSet<String>>,
}

pub(super) fn inventory(
    contents: &str,
) -> std::result::Result<BTreeMap<String, TaskDefinition>, String> {
    let mut tasks = BTreeMap::new();
    for (index, entry) in read_queue(contents)?.1.into_iter().enumerate() {
        let id = entry["id"]
            .as_str()
            .filter(|id| task_queue::valid_task_id(id))
            .ok_or_else(|| format!("task entry {} has a missing or invalid ID", index + 1))?
            .to_owned();
        for field in ["depends_on", "requirements"] {
            if !entry[field].is_sequence() {
                return Err(format!(
                    "cannot verify task `{id}`: {field} must be a sequence"
                ));
            }
        }
        let mut definition: TaskDefinition = serde_yaml::from_value(entry)
            .map_err(|error| format!("cannot verify task `{id}` definition: {error}"))?;
        definition.regression_tests = definition.regression_tests.filter(|set| !set.is_empty());
        definition.required_read_paths =
            definition.required_read_paths.filter(|set| !set.is_empty());
        if tasks.insert(id.clone(), definition).is_some() {
            return Err(format!(
                "duplicate task ID `{id}`; resolve both entries manually"
            ));
        }
    }
    Ok(tasks)
}

pub(super) fn ensure_preserved(source: &str, replacement: &str) -> std::result::Result<(), String> {
    let before = inventory(source)?;
    let after = inventory(replacement)?;
    for (id, definition) in &before {
        match after.get(id) {
            None => return Err(format!("replacement would remove task `{id}`")),
            Some(candidate) if candidate != definition => {
                return Err(format!(
                    "replacement would change the delivery identity, kind or references of task `{id}`"
                ));
            }
            Some(_) => {}
        }
    }
    if let Some(id) = after.keys().find(|id| !before.contains_key(*id)) {
        return Err(format!("replacement would introduce task `{id}`"));
    }
    Ok(())
}

pub(super) fn candidate(contents: &str, salvage: bool) -> std::result::Result<Candidate, String> {
    let mut reasons = Vec::new();
    let (component, entries) = read_queue(contents)?;
    let parsed_component =
        serde_yaml::from_value::<ComponentState>(component.unwrap_or(Value::Null))
            .map_err(|error| error.to_string())
            .and_then(|component| {
                task_queue::validate_component(&component).map_err(|error| error.to_string())?;
                Ok(component)
            });
    let mut component = match parsed_component {
        Ok(component) => component,
        Err(error) if salvage => {
            reasons.push(format!("replace invalid component metadata with unaccepted stale draft: {error}; component acceptance is required"));
            unaccepted_component()
        }
        Err(error) => return Err(error),
    };
    let mut tasks = Vec::with_capacity(entries.len());
    for (index, mut entry) in entries.into_iter().enumerate() {
        let id = entry["id"].as_str().unwrap_or("<missing ID>").to_owned();
        fill_missing_timestamp_metadata(&mut entry, &id, &mut reasons);
        if let Some(fields) = entry.as_mapping_mut() {
            for field in ["regression_tests", "required_read_paths"] {
                if fields.get(field).is_some_and(Value::is_null) {
                    fields.remove(field);
                    reasons.push(format!("task `{id}` {field}: null -> empty optional list"));
                }
            }
        }
        if salvage {
            recover_timestamps(&mut entry, &id, &mut reasons);
        }
        let mut task: Task = serde_yaml::from_value(entry)
            .map_err(|error| format!("task entry {} (`{id}`): {error}", index + 1))?;
        if salvage {
            reconcile(&mut task, &mut reasons);
        }
        tasks.push(task);
    }
    if salvage {
        component.revalidation = unaccepted_component().revalidation;
        reasons.push("invalidate prior revalidation authority: recovered queue is explicitly stale and requires component acceptance before task selection".to_owned());
    }
    let mut queue = TaskQueue {
        schema_version: TODO_QUEUE_VERSION,
        component,
        tasks,
    };
    task_queue::normalize_set_lists(&mut queue);
    queue.tasks = ordered_tasks(queue.tasks)?;
    let contents = task_queue::serialize(&queue).map_err(|error| error.to_string())?;
    reasons.push("normalize set lists and stable dependency declaration order without removing tasks or weakening their dependencies".to_owned());
    Ok(Candidate { contents, reasons })
}

fn fill_missing_timestamp_metadata(entry: &mut Value, id: &str, reasons: &mut Vec<String>) {
    let status = entry["status"].as_str().unwrap_or("<unknown>").to_owned();
    let Some(fields) = entry.as_mapping_mut() else {
        return;
    };
    let mut timestamps = match fields.get("timestamps") {
        None | Some(Value::Null) => serde_yaml::Mapping::new(),
        Some(Value::Mapping(timestamps)) => timestamps.clone(),
        Some(_) => return,
    };
    if timestamps
        .get("recovered")
        .is_some_and(|value| !value.is_bool())
    {
        return;
    }
    let missing_creation = timestamps.get("created_at").is_none_or(Value::is_null);
    let missing_update = timestamps.get("updated_at").is_none_or(Value::is_null);
    let unknown_completion = timestamps.get("completed_at").is_none_or(Value::is_null);
    let recover_completion = status == "completed"
        && unknown_completion
        && timestamps.get("recovered").and_then(Value::as_bool) != Some(true);
    if !(missing_creation || missing_update || recover_completion) {
        return;
    }
    let mut lower_bound = Timestamp::default_instant();
    let mut valid = true;
    for field in ["created_at", "updated_at", "completed_at"] {
        if let Some(value) = timestamps.get(field).filter(|value| !value.is_null()) {
            match serde_yaml::from_value::<Timestamp>(value.clone()) {
                Ok(date) if date.validate(field).is_ok() => {
                    lower_bound = lower_bound.min(date);
                }
                _ => {
                    valid = false;
                    break;
                }
            }
        }
    }
    if !valid {
        return;
    }
    let mut changes = Vec::new();
    if missing_creation {
        changes.push(format!(
            "created_at -> {lower_bound} (synthetic lower bound)"
        ));
        timestamps.insert("created_at".into(), Value::String(lower_bound.to_string()));
    }
    if missing_update {
        let creation = timestamps["created_at"].clone();
        changes.push(format!(
            "updated_at -> {creation:?} (synthetic lower bound)"
        ));
        timestamps.insert("updated_at".into(), creation);
    }
    if status == "completed" && unknown_completion {
        changes.push("completed_at -> null (unknown, not an inferred completion)".to_owned());
    }
    timestamps
        .entry("completed_at".into())
        .or_insert(Value::Null);
    timestamps.insert("recovered".into(), Value::Bool(true));
    fields.insert("timestamps".into(), Value::Mapping(timestamps));
    reasons.push(format!(
            "fill missing timestamp metadata for task `{id}`: {}; timestamps.recovered -> true; preserve status `{status}`, task data, dependency edges and recorded authority",
            changes.join("; ")
        ));
}

fn recover_timestamps(entry: &mut Value, id: &str, reasons: &mut Vec<String>) {
    let status = entry["status"].as_str().unwrap_or("<unknown>").to_owned();
    let valid = serde_yaml::from_value::<TaskTimestamps>(entry["timestamps"].clone()).is_ok_and(
        |timestamps| {
            timestamps.created_at.validate("created_at").is_ok()
                && timestamps.updated_at.validate("updated_at").is_ok()
                && timestamps
                    .completed_at
                    .as_ref()
                    .is_none_or(|date| date.validate("completed_at").is_ok())
                && (status != "completed"
                    || timestamps.completed_at.is_some()
                    || timestamps.recovered)
        },
    );
    if valid {
        return;
    }
    let Some(fields) = entry.as_mapping_mut() else {
        return;
    };
    let prior_reason = fields
        .get(Value::String("blocked_reason".to_owned()))
        .and_then(Value::as_str)
        .filter(|reason| !reason.trim().is_empty())
        .map(|reason| format!(" Original blocker: {reason}"))
        .unwrap_or_default();
    let reason = format!(
        "Recovery: original timestamp history is unknown or invalid (original claimed status: {status}); epoch timestamps are synthetic unknowns, not observed dates or completion evidence. Review the backup before explicit resumption.{prior_reason}"
    );
    fields.insert(
        Value::String("status".to_owned()),
        Value::String("blocked".to_owned()),
    );
    fields.insert(
        Value::String("blocked_reason".to_owned()),
        Value::String(reason),
    );
    for field in ["acceptance_id", "disposition"] {
        if fields
            .get(Value::String(field.to_owned()))
            .is_some_and(|value| !value.is_null())
        {
            fields.insert(Value::String(field.to_owned()), Value::Null);
            reasons.push(format!("task `{id}` {field} -> null: unknown timestamp history cannot assert prior finalization authority; original reference retained in backup"));
        }
    }
    let mut timestamps = serde_yaml::Mapping::new();
    for field in ["created_at", "updated_at"] {
        timestamps.insert(
            Value::String(field.to_owned()),
            Value::String(Timestamp::default_instant().to_string()),
        );
    }
    timestamps.insert(Value::String("completed_at".to_owned()), Value::Null);
    timestamps.insert(Value::String("recovered".to_owned()), Value::Bool(true));
    fields.insert(
        Value::String("timestamps".to_owned()),
        Value::Mapping(timestamps),
    );
    reasons.push(format!(
        "retain task `{id}` and its dependency edges: missing/invalid timestamps; status {status} -> blocked, completed_at -> null, created_at/updated_at -> synthetic epoch, timestamps.recovered -> true; original history is unknown and preserved in the backup, not reconstructed"
    ));
}

fn reconcile(task: &mut Task, reasons: &mut Vec<String>) {
    for (name, value) in [
        ("title", &mut task.title),
        ("description", &mut task.description),
        ("context", &mut task.context),
        ("purpose", &mut task.purpose),
        ("expected_outcome", &mut task.expected_outcome),
    ] {
        if value.as_str() != value.trim() {
            reasons.push(format!(
                "task `{}` {name}: {value:?} -> {:?} (trim surrounding whitespace)",
                task.id,
                value.trim()
            ));
            *value = value.trim().to_owned();
        }
    }
    let timestamps = &mut task.timestamps;
    if timestamps.created_at.validate("created_at").is_ok()
        && timestamps.updated_at.validate("updated_at").is_ok()
        && timestamps.updated_at < timestamps.created_at
    {
        reasons.push(format!("task `{}` updated_at: {} -> {} (assume creation time is authoritative; original retained)", task.id, timestamps.updated_at, timestamps.created_at));
        timestamps.updated_at = timestamps.created_at.clone();
    }
    if task.status == TaskStatus::Completed {
        if let Some(completed) = &mut timestamps.completed_at
            && completed.validate("completed_at").is_ok()
            && timestamps.updated_at.validate("updated_at").is_ok()
            && *completed < timestamps.updated_at
        {
            reasons.push(format!("task `{}` completed_at: {completed} -> {} (assume latest update is authoritative; this reconciles history, not new completion evidence)", task.id, timestamps.updated_at));
            *completed = timestamps.updated_at.clone();
        }
    } else if timestamps.completed_at.take().is_some() {
        reasons.push(format!("task `{}` completed_at -> null: retain non-completed status; discarded conflicting date remains in backup", task.id));
    }
    if matches!(
        task.status,
        TaskStatus::Blocked | TaskStatus::AwaitingDecision
    ) {
        if task
            .blocked_reason
            .as_deref()
            .is_none_or(|reason| reason.trim().is_empty())
        {
            reasons.push(format!(
                "task `{}` blocked_reason: {:?} -> recovery blocker; original rationale is unknown",
                task.id, task.blocked_reason
            ));
            task.blocked_reason = Some("Recovery: the original blocker reason was missing; inspect the retained backup before resuming.".to_owned());
        }
    } else if let Some(reason) = task.blocked_reason.take() {
        reasons.push(format!(
            "task `{}` blocked_reason: {reason:?} -> null (retain {:?} status)",
            task.id, task.status
        ));
    }
}

fn ordered_tasks(tasks: Vec<Task>) -> std::result::Result<Vec<Task>, String> {
    let mut positions = BTreeMap::new();
    for (index, task) in tasks.iter().enumerate() {
        if positions.insert(task.id.as_str(), index).is_some() {
            return Err(format!("duplicate task ID `{}`", task.id));
        }
    }
    let mut dependents = vec![Vec::new(); tasks.len()];
    let mut unresolved = Vec::with_capacity(tasks.len());
    let mut ready = BTreeSet::new();
    for (index, task) in tasks.iter().enumerate() {
        unresolved.push(task.depends_on.len());
        if task.depends_on.is_empty() {
            ready.insert(index);
        }
        for dependency in &task.depends_on {
            let position = positions.get(dependency.as_str()).ok_or_else(|| {
                format!("task `{}` depends on unknown task `{dependency}`", task.id)
            })?;
            dependents[*position].push(index);
        }
    }
    let mut order = Vec::with_capacity(tasks.len());
    while let Some(index) = ready.pop_first() {
        order.push(index);
        for &dependent in &dependents[index] {
            unresolved[dependent] -= 1;
            if unresolved[dependent] == 0 {
                ready.insert(dependent);
            }
        }
    }
    if let Some(index) = unresolved.iter().position(|&count| count != 0) {
        return Err(format!(
            "dependency cycle prevents ordering task `{}`",
            tasks[index].id
        ));
    }
    let mut tasks = tasks.into_iter().map(Some).collect::<Vec<_>>();
    order
        .into_iter()
        .map(|index| {
            tasks[index]
                .take()
                .ok_or_else(|| "invalid task ordering; a task would be repeated".to_owned())
        })
        .collect()
}
