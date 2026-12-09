//! Dynamic completion state derived from the active project.
//!
//! The shell's tab-completion offers two kinds of values. Static values
//! (verbs, flags, enum literals) come from the clap-derived command tree.
//! Dynamic values (component paths, task IDs, attempt IDs, model profile
//! names, and the active Git branch) come from the active project's durable
//! state. This module snapshots those dynamic sets so the completion engine
//! can resolve them in memory without touching the filesystem per keystroke.
//!
//! The snapshot is best-effort: each source contributes independently, so a
//! missing configuration, an unparsable queue, or an absent Git repository
//! degrades that one source to empty rather than aborting the whole shell.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value;

use crate::{project_state, task_queue};

/// A dynamic value domain the completion engine can resolve.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValueDomain {
    /// Authenticated decision response numbers for the explicit component.
    DecisionResponse,
    /// A component path relative to the component root; `.` is the root.
    Component,
    /// A queue-local task ID within one component.
    Task,
    /// An execution attempt ID for one task.
    Attempt,
    /// A model profile name from the agent configuration.
    Model,
    /// An agent role (developer, architect, security-reviewer).
    Role,
    /// The active Git branch of the project repository.
    Branch,
    /// Theme names from the theme registry (built-ins plus user specs).
    Theme,
}

/// Task and attempt data for one component.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ComponentScope {
    /// The component's tasks in durable queue order.
    pub tasks: Vec<task_queue::Task>,
    /// Attempt IDs grouped by task ID, in lexical order.
    pub attempts: BTreeMap<String, Vec<String>>,
}

/// A best-effort snapshot of the dynamic value sets offered by completion.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DynamicState {
    project_dir: Option<PathBuf>,
    #[cfg(test)]
    pub(crate) decision_actions:
        BTreeMap<String, Vec<crate::task_commands::decisions::ResponseAction>>,
    /// Component paths relative to the component root; `.` is the root.
    components: Vec<String>,
    /// Task and attempt scopes keyed by component path.
    pub(crate) scopes: BTreeMap<String, ComponentScope>,
    /// Model profile names across all roles, sorted and de-duplicated.
    models: Vec<String>,
    /// The active Git branch, when the project is inside a Git repository.
    branch: Option<String>,
    /// True when component discovery ran to completion and the component set
    /// is trustworthy; false when inspection was incomplete, so an empty
    /// projection must not be read as an empty inbox.
    complete: bool,
}

/// One read-only row of the decision inbox: a task awaiting a human decision.
/// Ordinary blockers are not decisions and never appear here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct InboxRow {
    /// The component path the task belongs to; `.` is the root component.
    pub component: String,
    /// The task's stable public identity, used to retain selection as rows change.
    pub task_id: String,
    /// The task's one-line title.
    pub title: String,
}

/// The outcome of projecting the decision inbox from a snapshot.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Inbox {
    /// Component discovery completed; the rows (possibly empty) are complete.
    Ready(Vec<InboxRow>),
    /// Component discovery was incomplete; the rows cannot be trusted.
    Incomplete,
}

impl DynamicState {
    /// Builds a snapshot directly from its parts.
    ///
    /// This is the injection point for tests and any caller that already holds
    /// the value sets; [`DynamicState::load`] is the filesystem-backed wrapper.
    #[allow(clippy::too_many_arguments)]
    #[allow(dead_code)]
    pub fn new(
        components: Vec<String>,
        scopes: BTreeMap<String, ComponentScope>,
        models: Vec<String>,
        branch: Option<String>,
    ) -> Self {
        Self {
            components,
            scopes,
            models,
            branch,
            project_dir: None,
            #[cfg(test)]
            decision_actions: BTreeMap::new(),
            // A hand-built snapshot is authoritative: its component set is
            // complete, so an empty projection is a genuinely empty inbox.
            complete: true,
        }
    }

    /// Builds a snapshot for `project_dir`.
    ///
    /// Never fails: an unreadable or absent source contributes nothing.
    pub fn load(project_dir: &Path) -> Self {
        let mut state = Self {
            project_dir: Some(project_dir.to_path_buf()),
            ..Self::default()
        };
        state.load_components_and_scopes(project_dir);
        state.load_models(project_dir);
        state.branch = git_branch(project_dir);
        state
    }

    /// Every component path offered for a `COMPONENT_DIR` value.
    pub fn components(&self) -> &[String] {
        &self.components
    }

    /// Task IDs for one component path, in queue order.
    pub fn task_ids_for(&self, component: &str) -> Vec<String> {
        self.scopes
            .get(component)
            .map(|scope| {
                task_queue::current_phases(&scope.tasks)
                    .into_iter()
                    .map(|task| task.public_id().to_owned())
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Runnable (uncompleted) task IDs for one component path.
    ///
    /// Excludes completed tasks and moves the next ready task (the first
    /// pending task whose dependencies are all completed) to the front, so
    /// completion offers it first.
    pub fn runnable_task_ids_for(&self, component: &str) -> Vec<String> {
        let Some(scope) = self.scopes.get(component) else {
            return Vec::new();
        };
        let mut runnable: Vec<String> = task_queue::current_phases(&scope.tasks)
            .into_iter()
            .filter(|task| task.status != task_queue::TaskStatus::Completed)
            .map(|task| task.public_id().to_owned())
            .collect();
        if let Some(ready) = task_queue::next_ready_task_id(&scope.tasks)
            && let Some(position) = runnable.iter().position(|id| *id == ready)
        {
            let promoted = runnable.remove(position);
            runnable.insert(0, promoted);
        }
        runnable
    }

    /// A short human label for one task: its durable status plus, when the
    /// queue records a title, a truncated title. Used for completion
    /// descriptions so candidates show `pending · Define the tests` rather
    /// than a bare ID.
    pub fn task_label(&self, component: &str, task_id: &str) -> Option<String> {
        let scope = self.scopes.get(component)?;
        let task = task_queue::current_phase(&scope.tasks, task_id)?;
        let status = match task.status {
            task_queue::TaskStatus::Pending => "pending",
            task_queue::TaskStatus::InProgress => "in-progress",
            task_queue::TaskStatus::Blocked => "blocked",
            task_queue::TaskStatus::AwaitingDecision => "awaiting-decision",
            task_queue::TaskStatus::Completed => "completed",
        };
        let status = task_queue::visible_status(task, status);
        if task.title.is_empty() {
            Some(status)
        } else {
            Some(format!("{status} · {}", super::truncate(&task.title, 48)))
        }
    }

    /// Finds a task by ID across every component, returning its component path.
    pub fn find_task(&self, task_id: &str) -> Option<(&str, &task_queue::Task)> {
        for (component, scope) in &self.scopes {
            if let Some(task) = task_queue::current_phase(&scope.tasks, task_id) {
                return Some((component.as_str(), task));
            }
        }
        None
    }

    /// Attempt IDs for one task within one component path.
    pub fn attempts_for(&self, component: &str, task: &str) -> &[String] {
        self.scopes
            .get(component)
            .and_then(|scope| {
                task_queue::current_phase(&scope.tasks, task)?;
                scope.attempts.get(task)
            })
            .map(|attempts| attempts.as_slice())
            .unwrap_or(&[])
    }

    /// Every task ID across every component, in component-then-queue order.
    pub fn all_task_ids(&self) -> Vec<String> {
        let mut tasks = Vec::new();
        for component in &self.components {
            tasks.extend(self.task_ids_for(component));
        }
        tasks
    }

    /// Projects the read-only decision inbox across every component.
    ///
    /// The inbox lists every task whose current phase is awaiting a human
    /// decision, in stable component-then-queue order. Ordinary blockers
    /// (`blocked`) are not decisions and never appear. When component
    /// discovery was incomplete the projection is reported as
    /// [`Inbox::Incomplete`] so an empty list is never mistaken for a
    /// genuinely empty inbox.
    pub(crate) fn inbox(&self) -> Inbox {
        if !self.complete {
            return Inbox::Incomplete;
        }
        let mut rows = Vec::new();
        for component in &self.components {
            let Some(scope) = self.scopes.get(component) else {
                continue;
            };
            for task in task_queue::current_phases(&scope.tasks) {
                if task.status == task_queue::TaskStatus::AwaitingDecision {
                    rows.push(InboxRow {
                        component: component.clone(),
                        task_id: task.public_id().to_owned(),
                        title: task.title.clone(),
                    });
                }
            }
        }
        Inbox::Ready(rows)
    }

    /// Every runnable task ID across every component.
    pub fn all_runnable_task_ids(&self) -> Vec<String> {
        let mut tasks = Vec::new();
        for component in &self.components {
            tasks.extend(self.runnable_task_ids_for(component));
        }
        tasks
    }

    /// Model profile names, sorted and de-duplicated.
    pub fn models(&self) -> &[String] {
        &self.models
    }

    /// The active Git branch, when known.
    pub fn branch(&self) -> Option<&str> {
        self.branch.as_deref()
    }

    fn load_components_and_scopes(&mut self, project_dir: &Path) {
        let Ok(inspection) = project_state::inspect_artifacts(project_dir) else {
            // Component discovery could not run; the component set is empty
            // but not trustworthy, so the inbox must read as incomplete.
            self.complete = false;
            return;
        };
        let Some(component_root) = inspection.component_root.clone() else {
            self.complete = false;
            return;
        };
        // Discovery ran to completion only when it also reported no error of
        // its own; a discovery error leaves a partial component set that the
        // inbox must not present as an empty list.
        self.complete = inspection.discovery_error.is_none();

        for component in &inspection.components {
            let key = component_key(&component.path);
            let component_dir = project_dir.join(&component_root).join(&component.path);
            let scope = read_component_scope(&component_dir);
            self.components.push(key.clone());
            self.scopes.insert(key, scope);
        }
    }

    pub(crate) fn decision_responses(
        &self,
        component: &str,
    ) -> Vec<crate::task_commands::decisions::ResponseAction> {
        if let Some(project) = &self.project_dir {
            return match crate::task_commands::decisions::response_actions(
                project,
                Path::new(component),
            ) {
                Ok(actions) => actions,
                Err(error) => {
                    tracing::debug!(component, %error, "no current decision responses for completion");
                    Vec::new()
                }
            };
        }
        #[cfg(test)]
        if let Some(actions) = self.decision_actions.get(component) {
            return actions.clone();
        }
        Vec::new()
    }

    fn load_models(&mut self, project_dir: &Path) {
        if !project_dir.join("kvist.toml").is_file()
            && !project_dir.join(".kvist/config.toml").is_file()
        {
            return;
        }
        let inspection = match crate::model_settings::inspect(project_dir) {
            Ok(inspection) => inspection,
            Err(error) => {
                tracing::warn!(%error, "model metadata unavailable for completion; model commands will report the cause");
                return;
            }
        };
        let mut names: Vec<String> = inspection
            .profiles
            .into_iter()
            .map(|profile| profile.name)
            .collect();
        names.sort();
        names.dedup();
        self.models = names;
    }
}

/// Maps a component's root-relative path to its completion spelling.
/// The root component (empty relative path) is spelled `.`.
fn component_key(relative_path: &Path) -> String {
    if relative_path.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        relative_path.to_string_lossy().into_owned()
    }
}

/// Reads one component's task queue and attempt journal into a scope.
fn read_component_scope(component_dir: &Path) -> ComponentScope {
    let mut scope = ComponentScope::default();
    if let Some(queue) = read_queue(component_dir) {
        scope.tasks = queue.tasks;
    }
    scope.attempts = read_attempts(component_dir);
    for phase in scope
        .tasks
        .iter()
        .filter(|phase| phase.public_id() != phase.id)
    {
        if let Some(mut attempts) = scope.attempts.remove(&phase.id) {
            scope
                .attempts
                .entry(phase.public_id().to_owned())
                .or_default()
                .append(&mut attempts);
        }
    }
    for attempts in scope.attempts.values_mut() {
        attempts.sort();
        attempts.dedup();
    }
    scope
}

/// Parses a component's `TODOS.yaml`, returning `None` when absent or invalid.
fn read_queue(component_dir: &Path) -> Option<task_queue::TaskQueue> {
    let path = component_dir.join("TODOS.yaml");
    let contents = fs::read_to_string(path).ok()?;
    task_queue::parse(&contents).ok()
}

/// Reads `.kvist-attempts/*.jsonl` into attempt IDs grouped by task.
fn read_attempts(component_dir: &Path) -> BTreeMap<String, Vec<String>> {
    let attempts_dir = component_dir.join(".kvist-attempts");
    let Ok(entries) = fs::read_dir(&attempts_dir) else {
        return BTreeMap::new();
    };

    let mut attempts: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Some(file_name) = path.file_name().and_then(|name| name.to_str()) else {
            continue;
        };
        if path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
            continue;
        }
        let Some(task_id) = file_name.strip_suffix(".jsonl") else {
            continue;
        };

        let ids = read_attempt_ids(&path);
        if !ids.is_empty() {
            attempts.insert(task_id.to_owned(), ids);
        }
    }
    attempts
}

/// Extracts the ordered, unique `attempt_id` values from one JSONL journal.
fn read_attempt_ids(path: &Path) -> Vec<String> {
    let contents = match fs::read_to_string(path) {
        Ok(contents) => contents,
        Err(_) => return Vec::new(),
    };
    let mut seen = std::collections::BTreeSet::new();
    let mut ids = Vec::new();
    for line in contents.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(id) = value.get("attempt_id").and_then(Value::as_str)
            && seen.insert(id.to_owned())
        {
            ids.push(id.to_owned());
        }
    }
    ids.sort();
    ids
}

/// Resolves the active Git branch via `git rev-parse --abbrev-ref HEAD`.
fn git_branch(project_dir: &Path) -> Option<String> {
    let output = Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(project_dir)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let branch = String::from_utf8_lossy(&output.stdout).trim().to_owned();
    if branch.is_empty() || branch == "HEAD" {
        return None;
    }
    Some(branch)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, contents: &str) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, contents).unwrap();
    }

    /// A valid, minimal `TODOS.yaml` with two tasks.
    const QUEUE: &str = r#"schema_version: 1
component:
  requirements_revision: sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
  contract_revision: sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb
  design_revision: sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc
  parent_contract: null
  revalidation:
    state: current
    checked_at: 2026-08-13T20:19:53Z
    stale_since: null
    causes: []
tasks:
  - id: write-tests
    title: Write tests
    description: Define tests.
    context: Context.
    purpose: Purpose.
    expected_outcome: Outcome.
    kind: test
    status: pending
    depends_on: []
    requirements: []
    timestamps:
      created_at: 2026-08-13T20:19:53Z
      updated_at: 2026-08-13T20:19:53Z
      completed_at: null
    blocked_reason: null
  - id: implement-code
    title: Implement
    description: Implement.
    context: Context.
    purpose: Purpose.
    expected_outcome: Outcome.
    kind: implementation
    status: pending
    depends_on:
      - write-tests
    requirements: []
    timestamps:
      created_at: 2026-08-13T20:19:53Z
      updated_at: 2026-08-13T20:19:53Z
      completed_at: null
    blocked_reason: null
"#;

    #[test]
    fn empty_state_for_an_absent_project() {
        let dir = tempfile::tempdir().unwrap();
        let state = DynamicState::load(dir.path());
        assert!(state.components().is_empty());
        assert!(state.models().is_empty());
        assert!(state.branch().is_none());
        assert!(state.all_task_ids().is_empty());
    }

    fn task_ids(tasks: &[task_queue::Task]) -> Vec<&str> {
        tasks.iter().map(|task| task.id.as_str()).collect()
    }

    #[test]
    fn reads_component_tasks_and_attempts() {
        let dir = tempfile::tempdir().unwrap();
        // A bare directory with a queue is not a discovered component (the
        // project must be Current), so exercise the scope reader directly.
        let component = dir.path().join("comp");
        write(&component.join("TODOS.yaml"), QUEUE);
        let attempts = component.join(".kvist-attempts");
        write(
            &attempts.join("write-tests.jsonl"),
            "{\"phase\":\"spawn\",\"task_id\":\"write-tests\",\"attempt_id\":\"attempt-0002\"}\n\
             {\"phase\":\"complete\",\"task_id\":\"write-tests\",\"attempt_id\":\"attempt-0001\"}\n\
             {\"phase\":\"spawn\",\"task_id\":\"write-tests\",\"attempt_id\":\"attempt-0002\"}\n\
             not-json\n",
        );
        write(
            &attempts.join("implement-code.jsonl"),
            "{\"attempt_id\":\"attempt-0001\"}\n",
        );
        // A non-jsonl file must be ignored.
        write(&attempts.join("notes.txt"), "ignored\n");

        let scope = read_component_scope(&component);
        assert_eq!(
            task_ids(&scope.tasks),
            vec!["write-tests", "implement-code"]
        );
        assert_eq!(
            scope.attempts.get("write-tests"),
            Some(&vec!["attempt-0001".to_owned(), "attempt-0002".to_owned()])
        );
        assert_eq!(
            scope.attempts.get("implement-code"),
            Some(&vec!["attempt-0001".to_owned()])
        );
        assert_eq!(scope.attempts.len(), 2);
    }

    #[test]
    fn tolerates_a_missing_or_invalid_queue() {
        let dir = tempfile::tempdir().unwrap();
        let component = dir.path().join("comp");
        fs::create_dir_all(&component).unwrap();
        assert!(read_component_scope(&component).tasks.is_empty());

        write(&component.join("TODOS.yaml"), "schema_version: [\n");
        assert!(read_component_scope(&component).tasks.is_empty());
    }

    #[test]
    fn component_key_maps_root_to_dot() {
        assert_eq!(component_key(Path::new(".")), ".");
        assert_eq!(component_key(Path::new("")), ".");
        assert_eq!(component_key(Path::new("maerg")), "maerg");
        assert_eq!(component_key(Path::new("maerg/src")), "maerg/src");
    }

    #[test]
    fn git_branch_returns_none_outside_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        assert!(git_branch(dir.path()).is_none());
    }

    fn task(id: &str, status: task_queue::TaskStatus, deps: &[&str]) -> task_queue::Task {
        task_queue::Task {
            item: None,
            id: id.to_owned(),
            title: id.to_owned(),
            description: String::new(),
            context: String::new(),
            purpose: String::new(),
            expected_outcome: String::new(),
            regression_tests: Vec::new(),
            required_read_paths: Vec::new(),
            kind: task_queue::TaskKind::Test,
            status,
            depends_on: deps.iter().map(|dep| (*dep).to_owned()).collect(),
            requirements: Vec::new(),
            timestamps: task_queue::TaskTimestamps {
                created_at: task_queue::Timestamp::default(),
                updated_at: task_queue::Timestamp::default(),
                completed_at: None,
                recovered: false,
            },
            blocked_reason: None,
            recovery_state: None,
            acceptance_id: None,
            disposition: None,
        }
    }

    fn state_with_tasks(tasks: Vec<task_queue::Task>) -> DynamicState {
        let mut scopes = BTreeMap::new();
        scopes.insert(
            ".".to_owned(),
            ComponentScope {
                tasks,
                attempts: BTreeMap::new(),
            },
        );
        DynamicState::new(vec![".".to_owned()], scopes, Vec::new(), None)
    }

    #[test]
    fn runnable_task_ids_promote_the_next_ready_task_to_the_front() {
        // `later` is listed first but waits on `dep`; `dep` is the ready task.
        let state = state_with_tasks(vec![
            task("later", task_queue::TaskStatus::Pending, &["dep"]),
            task("dep", task_queue::TaskStatus::Pending, &[]),
        ]);
        assert_eq!(
            state.runnable_task_ids_for("."),
            vec!["dep".to_owned(), "later".to_owned()]
        );

        // Once `dep` completes, `later` becomes the ready task.
        let state = state_with_tasks(vec![
            task("later", task_queue::TaskStatus::Pending, &["dep"]),
            task("dep", task_queue::TaskStatus::Completed, &[]),
        ]);
        assert_eq!(state.runnable_task_ids_for("."), vec!["later".to_owned()]);
    }

    #[test]
    fn runnable_task_ids_exclude_completed_and_keep_queue_order_when_nothing_is_ready() {
        let state = state_with_tasks(vec![
            task("a", task_queue::TaskStatus::Completed, &[]),
            task("b", task_queue::TaskStatus::Blocked, &[]),
            task("c", task_queue::TaskStatus::InProgress, &[]),
        ]);
        assert_eq!(
            state.runnable_task_ids_for("."),
            vec!["b".to_owned(), "c".to_owned()]
        );
    }
    /// Initializes a bare directory as a Current Kvist project (default
    /// component root `src`, empty root queue).
    fn current_project(dir: &Path) {
        crate::init::initialize(dir).expect("initializes a bare directory");
    }

    #[test]
    fn task_label_combines_status_and_title() {
        let mut tasks = vec![task("a", task_queue::TaskStatus::Pending, &[])];
        tasks[0].title = "Define the tests".to_owned();
        let state = state_with_tasks(tasks);
        assert_eq!(
            state.task_label(".", "a"),
            Some("pending · Define the tests".to_owned())
        );
        // An empty title leaves the bare status; an unknown task is `None`.
        let mut bare = vec![task("b", task_queue::TaskStatus::Blocked, &[])];
        bare[0].title = String::new();
        let state = state_with_tasks(bare);
        assert_eq!(state.task_label(".", "b"), Some("blocked".to_owned()));
        assert_eq!(state.task_label(".", "ghost"), None);
        // A long title is truncated to 48 characters including the ellipsis.
        let mut long = vec![task("c", task_queue::TaskStatus::Pending, &[])];
        long[0].title = "x".repeat(80);
        let state = state_with_tasks(long);
        let label = state.task_label(".", "c").expect("label");
        let title = label.strip_prefix("pending · ").expect("status prefix");
        assert_eq!(title.chars().count(), 48);
        assert!(title.ends_with("..."));
    }

    #[test]
    fn find_task_locates_a_task_in_its_component() {
        let mut scopes = BTreeMap::new();
        scopes.insert(
            "a".to_owned(),
            ComponentScope {
                tasks: vec![task("t1", task_queue::TaskStatus::Pending, &[])],
                attempts: BTreeMap::new(),
            },
        );
        scopes.insert(
            "b".to_owned(),
            ComponentScope {
                tasks: vec![task("t2", task_queue::TaskStatus::Pending, &[])],
                attempts: BTreeMap::new(),
            },
        );
        let state = DynamicState::new(
            vec!["a".to_owned(), "b".to_owned()],
            scopes,
            Vec::new(),
            None,
        );
        let (component, found) = state.find_task("t1").expect("task found");
        assert_eq!(component, "a");
        assert_eq!(found.id, "t1");
        assert!(state.find_task("ghost").is_none());
    }

    #[test]
    fn all_task_ids_follow_component_then_queue_order() {
        let mut scopes = BTreeMap::new();
        scopes.insert(
            "maerg".to_owned(),
            ComponentScope {
                tasks: vec![
                    task("write-tests", task_queue::TaskStatus::Pending, &[]),
                    task(
                        "implement-code",
                        task_queue::TaskStatus::Pending,
                        &["write-tests"],
                    ),
                ],
                attempts: BTreeMap::new(),
            },
        );
        scopes.insert(
            ".".to_owned(),
            ComponentScope {
                tasks: vec![task("root-task", task_queue::TaskStatus::Completed, &[])],
                attempts: BTreeMap::new(),
            },
        );
        let state = DynamicState::new(
            vec![".".to_owned(), "maerg".to_owned()],
            scopes,
            Vec::new(),
            None,
        );
        assert_eq!(
            state.all_task_ids(),
            vec![
                "root-task".to_owned(),
                "write-tests".to_owned(),
                "implement-code".to_owned(),
            ]
        );
        // Runnable means uncompleted: the finished root task drops out, and
        // the ready task (`write-tests`) is promoted ahead of its dependent.
        assert_eq!(
            state.all_runnable_task_ids(),
            vec!["write-tests".to_owned(), "implement-code".to_owned()]
        );
    }

    #[test]
    fn inbox_projects_only_awaiting_decisions() {
        // A synthetic two-component fixture: the root component has one task
        // awaiting a human decision, and the child component has one task
        // awaiting a decision plus one ordinary blocker.
        let mut scopes = BTreeMap::new();
        scopes.insert(
            ".".to_owned(),
            ComponentScope {
                tasks: vec![task(
                    "root-decision",
                    task_queue::TaskStatus::AwaitingDecision,
                    &[],
                )],
                attempts: BTreeMap::new(),
            },
        );
        scopes.insert(
            "child".to_owned(),
            ComponentScope {
                tasks: vec![
                    task(
                        "child-decision",
                        task_queue::TaskStatus::AwaitingDecision,
                        &[],
                    ),
                    task("child-blocked", task_queue::TaskStatus::Blocked, &[]),
                ],
                attempts: BTreeMap::new(),
            },
        );
        let state = DynamicState::new(
            vec![".".to_owned(), "child".to_owned()],
            scopes,
            Vec::new(),
            None,
        );

        // The inbox lists only the awaiting decisions, in stable
        // component-then-queue order (the root `.` sorts before `child`).
        // The ordinary blocker is not a decision and is absent.
        assert_eq!(
            state.inbox(),
            Inbox::Ready(vec![
                InboxRow {
                    component: ".".to_owned(),
                    task_id: "root-decision".to_owned(),
                    title: "root-decision".to_owned(),
                },
                InboxRow {
                    component: "child".to_owned(),
                    task_id: "child-decision".to_owned(),
                    title: "child-decision".to_owned(),
                },
            ])
        );

        // Incomplete discovery is distinguishable from an empty inbox: a
        // snapshot whose component set is not trustworthy reports
        // `Incomplete`, never an empty `Ready` list.
        assert_eq!(DynamicState::default().inbox(), Inbox::Incomplete);

        // A complete project with no awaiting decisions is an empty inbox,
        // which is a different, trustworthy outcome from `Incomplete`.
        let empty = DynamicState::new(Vec::new(), BTreeMap::new(), Vec::new(), None);
        assert_eq!(empty.inbox(), Inbox::Ready(Vec::new()));
    }

    #[test]
    fn load_end_to_end_discovers_components_and_tasks() {
        let dir = tempfile::tempdir().unwrap();
        current_project(dir.path());
        // A child component under the default component root `src`.
        write(
            &dir.path().join("src").join("demo").join("TODOS.yaml"),
            QUEUE,
        );
        write(
            &dir.path()
                .join("src")
                .join("demo")
                .join(".kvist-attempts")
                .join("write-tests.jsonl"),
            "{\"attempt_id\":\"attempt-0001\"}\n",
        );

        let state = DynamicState::load(dir.path());
        assert_eq!(state.components(), &[".".to_owned(), "demo".to_owned()]);
        assert!(state.task_ids_for(".").is_empty());
        assert_eq!(
            state.task_ids_for("demo"),
            vec!["write-tests".to_owned(), "implement-code".to_owned()]
        );
        assert_eq!(
            state.attempts_for("demo", "write-tests"),
            &["attempt-0001".to_owned()]
        );
        // The ready task comes first: `implement-code` depends on
        // `write-tests`, so the ready task is `write-tests`.
        assert_eq!(
            state.runnable_task_ids_for("demo"),
            vec!["write-tests".to_owned(), "implement-code".to_owned()]
        );
    }

    #[test]
    fn model_completion_includes_disabled_registry_definitions_for_management() {
        let dir = tempfile::tempdir().unwrap();
        current_project(dir.path());
        fs::write(dir.path().join("providers.toml"),
            "schema_version = 1\n[profiles.registry-enabled.backend]\nkind = \"native\"\nprovider = \"ollama\"\nmodel = \"fixture\"\n\
             [profiles.registry-disabled]\nenabled = false\n[profiles.registry-disabled.backend]\nkind = \"native\"\nprovider = \"ollama\"\nmodel = \"old-fixture\"\n").unwrap();
        fs::write(dir.path().join("kvist.toml"),
            "schema_version = 1\ncomponent_root = \"src\"\n[agent.registry]\npath = \"providers.toml\"\n\
             [agent.roles.developer]\nprofile = \"registry-enabled\"\n").unwrap();
        let state = DynamicState::load(dir.path());
        let tree = crate::bark::tree::build_root();
        for verb in ["show", "enable", "disable", "remove"] {
            let input = format!("agent {verb} registry-");
            let candidates = crate::bark::completion::KvistCompleter::resolve(
                &tree,
                &state,
                None,
                &input,
                input.len(),
            );
            assert!(
                candidates
                    .iter()
                    .any(|candidate| candidate.value == "registry-disabled"),
                "disabled definition missing from {input}: {candidates:?}"
            );
        }
    }

    #[test]
    fn load_models_reads_the_project_profiles() {
        let dir = tempfile::tempdir().unwrap();
        current_project(dir.path());
        fs::write(
            dir.path().join("kvist.toml"),
            "schema_version = 1\ncomponent_root = \"src\"\n\n\
             [agent.profiles.local-model]\nprovider = \"custom\"\n\n\
             [agent.profiles.other-model]\nprovider = \"custom\"\n",
        )
        .unwrap();

        let state = DynamicState::load(dir.path());
        let models = state.models();
        // The project profiles are always offered, whatever the user's global
        // configuration contains (which tests must not depend on).
        assert!(models.contains(&"local-model".to_owned()));
        assert!(models.contains(&"other-model".to_owned()));
        // The merged list is sorted and de-duplicated.
        let mut sorted = models.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted, *models);
    }

    #[test]
    fn git_branch_reads_the_active_branch_inside_a_repository() {
        let dir = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| {
            std::process::Command::new("git")
                .args(args)
                .current_dir(dir.path())
                .env("GIT_CONFIG_GLOBAL", "/dev/null")
                .env("GIT_CONFIG_SYSTEM", "/dev/null")
                .env("GIT_AUTHOR_NAME", "Kvist Test")
                .env("GIT_AUTHOR_EMAIL", "test@kvist.local")
                .env("GIT_COMMITTER_NAME", "Kvist Test")
                .env("GIT_COMMITTER_EMAIL", "test@kvist.local")
                .output()
                .expect("runs git")
        };
        git(&["init", "-b", "main"]);
        fs::write(dir.path().join("file.txt"), "x\n").unwrap();
        git(&["add", "file.txt"]);
        git(&["commit", "-m", "initial"]);

        assert_eq!(git_branch(dir.path()), Some("main".to_owned()));
    }
}
