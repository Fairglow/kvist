use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

use crate::{
    Result,
    context::ProjectContext,
    task_commands::{
        TaskContext, read_queue, resolve_task_spec, validate_continuous_context,
        workspace_run_components,
    },
    task_queue::{Task, TaskStatus, awaiting_decision_count},
};

pub(super) enum RunProgress {
    Component(TaskProgress),
    Project {
        components: Vec<TaskProgress>,
        current: Option<usize>,
    },
}

impl RunProgress {
    pub(super) fn new(
        project: &Path,
        component: Option<&Path>,
        spec: Option<&str>,
    ) -> Result<Self> {
        if let Some(component) = component {
            return TaskProgress::new(project, component, spec).map(Self::Component);
        }
        let components = workspace_run_components(project)?
            .into_iter()
            .map(|context| TaskProgress::for_context(context, None))
            .collect::<Result<Vec<_>>>()?;
        Ok(Self::Project {
            components,
            current: None,
        })
    }

    pub(super) fn current(&self) -> Option<&TaskProgress> {
        match self {
            Self::Component(progress) => Some(progress),
            Self::Project {
                components,
                current,
            } => current.and_then(|index| components.get(index)),
        }
    }

    pub(super) fn awaiting_decisions(&self) -> Option<usize> {
        let count = |progress: &TaskProgress| {
            progress
                .state
                .as_ref()
                .ok()
                .map(|state| state.awaiting_decisions)
        };
        match self {
            Self::Component(progress) => count(progress),
            Self::Project { components, .. } => components.iter().map(count).sum(),
        }
    }

    pub(super) fn refresh(&mut self) -> bool {
        match self {
            Self::Component(progress) => progress.refresh(),
            Self::Project {
                components,
                current,
            } => {
                let mut changed = false;
                for progress in components.iter_mut() {
                    changed |= progress.refresh();
                }
                if let Some(active) = components.iter().position(|progress| {
                    progress
                        .state
                        .as_ref()
                        .is_ok_and(|state| state.active.is_some())
                }) {
                    changed |= Some(active) != *current;
                    *current = Some(active);
                }
                changed
            }
        }
    }
}

pub(super) struct TaskProgress {
    pub(super) component: String,
    directory: PathBuf,
    selected: Option<String>,
    already_active: BTreeSet<String>,
    next_read: Instant,
    pub(super) state: std::result::Result<QueueProgress, String>,
}

#[derive(PartialEq, Eq)]
pub(super) struct QueueProgress {
    pub(super) active: Option<(usize, String)>,
    pub(super) completed: usize,
    pub(super) total: usize,
    awaiting_decisions: usize,
}

impl TaskProgress {
    fn new(project: &Path, component: &Path, spec: Option<&str>) -> Result<Self> {
        let component = ProjectContext {
            project_dir: project.to_path_buf(),
        }
        .resolve_component(Some(component))?;
        let context = validate_continuous_context(project, &component)?;
        Self::for_context(context, spec)
    }

    fn for_context(context: TaskContext, spec: Option<&str>) -> Result<Self> {
        let component = context.component_path;
        let queue = read_queue(&context.component_dir)?;
        let selected = spec.and_then(|spec| resolve_task_spec(&queue.tasks, spec));
        let already_active = queue
            .tasks
            .iter()
            .filter(|task| task.status == TaskStatus::InProgress)
            .map(|task| task.id.clone())
            .collect::<BTreeSet<_>>();
        let state = Ok(summarize(
            &queue.tasks,
            selected.as_deref(),
            &already_active,
        ));
        Ok(Self {
            component: if component.as_os_str().is_empty() {
                ".".into()
            } else {
                component.display().to_string()
            },
            directory: context.component_dir,
            selected,
            already_active,
            next_read: Instant::now(),
            state,
        })
    }

    pub(super) fn refresh(&mut self) -> bool {
        let now = Instant::now();
        if now < self.next_read {
            return false;
        }
        self.next_read = now + Duration::from_millis(500);
        let state = read_queue(&self.directory)
            .map(|queue| summarize(&queue.tasks, self.selected.as_deref(), &self.already_active))
            .map_err(|error| error.to_string());
        let changed = state != self.state;
        self.state = state;
        changed
    }
}

fn summarize(
    tasks: &[Task],
    selected: Option<&str>,
    already_active: &BTreeSet<String>,
) -> QueueProgress {
    let visible = crate::task_queue::current_phases(tasks);
    let active = visible
        .iter()
        .enumerate()
        .find(|(_, task)| match selected {
            Some(id) => {
                task.public_id() == id
                    && matches!(task.status, TaskStatus::Pending | TaskStatus::InProgress)
            }
            None => task.status == TaskStatus::InProgress && !already_active.contains(&task.id),
        })
        .map(|(index, task)| {
            let label = if task.item.is_some() {
                format!("{} · {}", task.public_id(), task.phase_label())
            } else {
                task.public_id().to_owned()
            };
            (index + 1, label)
        });
    QueueProgress {
        active,
        completed: visible
            .iter()
            .filter(|task| task.status == TaskStatus::Completed)
            .count(),
        total: visible.len(),
        awaiting_decisions: awaiting_decision_count(tasks),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CommitFrequency;
    use ratatui::{Terminal, backend::TestBackend};

    #[test]
    fn project_progress_follows_active_tasks_between_queues() {
        let dir = tempfile::tempdir().unwrap();
        let mut queue = crate::task_queue::parse(include_str!("../../../../TODOS.yaml")).unwrap();
        queue.tasks.truncate(1);
        queue.tasks[0].item = None;
        queue.tasks[0].status = TaskStatus::Pending;
        queue.tasks[0].blocked_reason = None;
        queue.tasks[0].timestamps.completed_at = None;
        let write_queue = |path: &Path, queue: &crate::task_queue::TaskQueue| {
            std::fs::write(
                path.join("TODOS.yaml"),
                crate::task_queue::serialize(queue).unwrap(),
            )
            .unwrap();
        };
        let mut components = Vec::new();
        for name in ["first", "second"] {
            let directory = dir.path().join(name);
            std::fs::create_dir(&directory).unwrap();
            write_queue(&directory, &queue);
            components.push(
                TaskProgress::for_context(
                    TaskContext {
                        project_dir: dir.path().into(),
                        component_path: name.into(),
                        component_dir: directory,
                    },
                    None,
                )
                .unwrap(),
            );
        }
        let mut progress = RunProgress::Project {
            components,
            current: None,
        };
        queue.tasks[0].status = TaskStatus::InProgress;
        write_queue(&dir.path().join("first"), &queue);
        assert!(progress.refresh());
        assert_eq!(progress.current().unwrap().component, "first");

        queue.tasks[0].status = TaskStatus::AwaitingDecision;
        queue.tasks[0].blocked_reason = Some("Choose an approach.".into());
        write_queue(&dir.path().join("first"), &queue);
        queue.tasks[0].status = TaskStatus::InProgress;
        queue.tasks[0].blocked_reason = None;
        write_queue(&dir.path().join("second"), &queue);
        if let RunProgress::Project { components, .. } = &mut progress {
            for component in components {
                component.next_read = Instant::now();
            }
        }
        assert!(progress.refresh());
        assert_eq!(progress.current().unwrap().component, "second");
        assert_eq!(progress.awaiting_decisions(), Some(1));
    }

    #[test]
    fn task_header_uses_executing_component_and_declared_queue_progress() {
        let mut queue = crate::task_queue::parse(include_str!("../../../../TODOS.yaml")).unwrap();
        queue.tasks.truncate(4);
        for (task, (id, status)) in queue.tasks.iter_mut().zip([
            ("earlier-completed", TaskStatus::Completed),
            ("pre-existing-in-progress", TaskStatus::InProgress),
            ("actual-active-task", TaskStatus::InProgress),
            ("unresolved-task", TaskStatus::AwaitingDecision),
        ]) {
            task.id = id.to_owned();
            task.item = None;
            task.status = status;
        }
        let dir = tempfile::tempdir().unwrap();
        let mut workspace = super::super::Workspace::new(dir.path()).unwrap();
        *workspace.focus.lock().unwrap() = Some("transcript-focus".into());
        workspace.commit_frequency = Some(CommitFrequency::Task);
        let already_active = BTreeSet::from(["pre-existing-in-progress".into()]);
        workspace.task_progress = Some(RunProgress::Component(TaskProgress {
            component: "running-component".into(),
            directory: dir.path().into(),
            selected: None,
            next_read: Instant::now(),
            state: Ok(summarize(&queue.tasks, None, &already_active)),
            already_active,
        }));
        let mut terminal = Terminal::new(TestBackend::new(80, 24)).unwrap();
        terminal
            .draw(|frame| workspace.draw(frame).unwrap())
            .unwrap();
        let buffer = terminal.backend().buffer();
        let row = |y| (0..80).map(|x| buffer[(x, y)].symbol()).collect::<String>();
        assert!(row(0).contains("running-component | 1/4 complete (25%)"));
        assert!(!row(0).contains("Auto-commit"));
        assert!(!row(0).contains("transcript-focus"));
        assert!(row(1).contains("Tasks awaiting decisions: 1"));
        assert!(row(1).contains("Task 3/4: actual-active-task"));
    }
}
