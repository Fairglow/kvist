//! Markdown status projection; native status formats remain in `status`.

use std::fmt::Write;
use std::path::Path;

use crate::presentation::{fence, literal};
use crate::project_state::{
    ComponentArtifactState, ComponentInspection, ComponentState, ProjectInspection, ProjectState,
};
use crate::status::{
    QueueTaskFacts, checkpoint_guidance, checkpoint_label, checkpoint_path_state,
    checkpoint_summary, contract_hold_summary, dependency_ready, execution_blocker, first_line,
    handoff_hold_summary, is_finished, next_dispatch_task, queue_task_facts, read_component_queue,
    run_inspection,
};
use crate::task_commands::{CheckpointBlocker, decisions};
use crate::task_queue::{Task, TaskStatus};
use crate::vcs::{VcsArtifactState, VcsArtifactStatus};

/// Presents inspection and bounded queue facts as Markdown.
pub fn render(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    render_details(inspection, only_documents, only_impls, unfinished)
}

pub(super) fn render_component(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    render_details(inspection, only_documents, only_impls, unfinished)
}

/// The tracking issue of one durable artifact, when it needs attention.
fn vcs_issue(artifact: &VcsArtifactStatus) -> Option<String> {
    if artifact.state == VcsArtifactState::Tracked {
        return None;
    }
    Some(format!(
        "{}: {}",
        artifact.path.display(),
        artifact.state.description()
    ))
}

/// The number of untracked durable artifacts listed per report before the
/// count limit replaces the list.
const MAX_VCS_ISSUES_DISPLAYED: usize = 20;

fn render_context(inspection: &ProjectInspection, vcs_details: bool) -> String {
    let mut output = format!(
        "# Project Status\n\n**Project:** {}  \n**State:** {}\n\n",
        literal(&inspection.project_dir.display().to_string()),
        inspection.state.name()
    );
    // Valid root artifacts need no attention: only issues are listed, and
    // the exhaustive artifact listing belongs to `kvist validate`.
    if inspection
        .artifacts
        .iter()
        .any(|artifact| !artifact.is_valid())
    {
        output.push_str("## Project documents\n\n| Artifact | State |\n| --- | --- |\n");
        for artifact in &inspection.artifacts {
            if !artifact.is_valid() {
                let _ = writeln!(
                    output,
                    "| {} | {} |",
                    literal(&artifact.path),
                    literal(&artifact.status)
                );
            }
        }
    }
    for diagnostic in [&inspection.root_diagnostic, &inspection.discovery_error]
        .into_iter()
        .flatten()
    {
        let _ = write!(output, "\n**Diagnostic:** {}\n", literal(diagnostic));
    }
    if inspection.state != ProjectState::Current {
        let _ = write!(
            output,
            "\n**Next Step:** {}\n",
            crate::status::project_action_line(inspection)
        );
        let _ = writeln!(
            output,
            "\n**Guidance:** {}",
            crate::presentation::sanitize(&inspection.guidance)
        );
    }
    // Valid tracking needs no attention: only the VCS issue and its
    // diagnostics are reported; per-artifact tracking stays in `validate`.
    if !inspection
        .vcs
        .summary
        .starts_with("all required durable artifacts")
    {
        let _ = write!(output, "\n**VCS:** {}\n", literal(&inspection.vcs.summary));
    }
    if let Some(diagnostic) = &inspection.vcs.diagnostic {
        let _ = writeln!(output, "\n**VCS diagnostic:** {}", literal(diagnostic));
    }
    if vcs_details {
        for artifact in inspection
            .vcs
            .artifacts
            .iter()
            .filter_map(vcs_issue)
            .take(MAX_VCS_ISSUES_DISPLAYED)
        {
            let _ = writeln!(output, "\n**VCS artifact:** {}", literal(&artifact));
        }
    }
    if let Some(toolchain) = &inspection.toolchain {
        let _ = write!(
            output,
            "\n**Rust verification:** {} ({})\n",
            literal(toolchain.channel.as_deref().unwrap_or("not pinned")),
            match toolchain.available {
                Some(true) => "ready",
                Some(false) => "blocked",
                None => "offline admission required",
            }
        );
        if let Some(diagnostic) = &toolchain.diagnostic {
            let _ = writeln!(
                output,
                "\n**Toolchain diagnostic:** {}",
                literal(diagnostic)
            );
        }
    }
    output
}

fn render_details(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    let mut output = render_context(inspection, true);
    let execution_policy = std::cell::OnceCell::new();
    for component in &inspection.components {
        let queue = read_component_queue(inspection, component);
        let execution = execution_blocker(
            inspection,
            component,
            queue.as_ref().ok(),
            &execution_policy,
        );
        let run = run_inspection(inspection, component, queue.as_ref().ok());
        if unfinished
            && execution.is_none()
            && run.checkpoint.is_none()
            && is_finished(component, queue.as_ref().ok())
        {
            continue;
        }
        let path = if component.path.as_os_str().is_empty() {
            ".".to_owned()
        } else {
            component.path.display().to_string()
        };
        // Valid artifacts need no attention: the component states one ready
        // line and lists only artifacts that need attention. The exhaustive
        // artifact listing belongs to `kvist validate`; an explicit artifact
        // filter still lists the selected artifacts with their states.
        let selected: Vec<&crate::project_state::ComponentArtifactInspection> = component
            .artifacts
            .iter()
            .filter(|artifact| {
                (!only_impls || artifact.path == "IMPL.md")
                    && (!only_documents
                        || matches!(
                            artifact.path,
                            "REQUIREMENTS.md" | "CONTRACT.md" | "DESIGN.md"
                        ))
            })
            .collect();
        let attention: Vec<String> = selected
            .iter()
            .filter(|artifact| artifact.state != ComponentArtifactState::Valid)
            .map(|artifact| format!("{}: {}", literal(artifact.path), artifact.state.name()))
            .collect();
        let documents = if only_documents || only_impls {
            format!(
                "{} selected artifact(s): {}",
                selected.len(),
                selected
                    .iter()
                    .map(|artifact| format!(
                        "{} ({})",
                        literal(artifact.path),
                        artifact.state.name()
                    ))
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        } else if attention.is_empty() {
            "all valid".to_owned()
        } else {
            format!("{} issue(s): {}", attention.len(), attention.join(", "))
        };
        let _ = write!(
            output,
            "\n## Component: {}\n\n**State:** {}\n**Documents:** {}\n",
            literal(&path),
            component.state.name(),
            literal(&documents)
        );
        if !only_impls {
            for cause in &component.revalidation_causes {
                let _ = write!(
                    output,
                    "\n### Changed document: {}\n\n| Revision | Digest |\n| --- | --- |\n| expected | {} |\n| observed | {} |\n",
                    literal(&cause.path),
                    literal(&cause.expected_revision),
                    literal(&cause.observed_revision)
                );
                let path = inspection
                    .component_root
                    .as_deref()
                    .unwrap_or(Path::new("."))
                    .join(&component.path)
                    .join(&cause.path);
                let path = path
                    .components()
                    .filter(|part| *part != std::path::Component::CurDir)
                    .collect::<std::path::PathBuf>();
                let argument = path.to_string_lossy();
                let argument = if argument
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-'))
                {
                    argument.into_owned()
                } else {
                    crate::task_commands::decisions::component_argument(&path)
                };
                let _ = write!(
                    output,
                    "\n**Review under Git:**\n\n{}\n",
                    fence(&format!("git diff HEAD -- {argument}"), "sh")
                );
            }
        }
        match queue {
            Ok(queue) => {
                // Ready work is summarized, never itemized: a count of ready
                // tasks and the next task name. Blocked and awaiting-decision
                // tasks are the attention section and stay detailed below.
                let QueueTaskFacts {
                    total,
                    completed,
                    ready_count,
                    in_progress,
                    blocked,
                    awaiting,
                    next,
                } = queue_task_facts(&queue, &run);
                if total > 0 && completed == total {
                    let _ = write!(
                        output,
                        "\n**Tasks:** all done ({completed}/{total} completed)\n"
                    );
                } else if ready_count == 0
                    && in_progress == 0
                    && blocked.is_empty()
                    && awaiting.is_empty()
                {
                    let _ = write!(
                        output,
                        "\n**Tasks:** {completed}/{total} completed; no ready task; \
                         inspect dependencies or blockers\n"
                    );
                    if total == 0 {
                        let _ = writeln!(
                            output,
                            "\n**Next:** add tasks to this component's TODOS.yaml \
                             to start work here.\n"
                        );
                    }
                } else {
                    let _ = write!(output, "\n**Tasks:** {ready_count} ready of {total}");
                    let mut parts = Vec::new();
                    if in_progress > 0 {
                        parts.push(format!("{in_progress} in-progress"));
                    }
                    if !blocked.is_empty() {
                        parts.push(format!("{} blocked", blocked.len()));
                    }
                    if !awaiting.is_empty() {
                        parts.push(format!("{} awaiting-decision", awaiting.len()));
                    }
                    if completed > 0 {
                        parts.push(format!("{completed} completed"));
                    }
                    if !parts.is_empty() {
                        let _ = write!(output, " ({})", parts.join(", "));
                    }
                    let _ = writeln!(output);
                }
                if let Some(next) = next
                    && execution.is_none()
                {
                    if let Some(command) = ready_command(inspection, component, next.public_id()) {
                        if component.state == ComponentState::Blocked {
                            let _ = writeln!(
                                output,
                                "\n**Next:** {}; continue independent work with \
                                 `{command}`. Blocked tasks remain paused.",
                                literal(next.public_id())
                            );
                        } else {
                            let _ = writeln!(
                                output,
                                "\n**Next:** {} — `{command}`",
                                literal(next.public_id())
                            );
                        }
                    } else {
                        let _ = writeln!(output, "\n**Next:** {}", literal(next.public_id()));
                    }
                } else if let Some(next) = dependency_ready(&queue).next() {
                    let _ = writeln!(
                        output,
                        "\n**Dependency-ready, not dispatchable:** {}. See diagnostics below before starting work.",
                        literal(next.public_id()),
                    );
                }
                for task in blocked {
                    render_attention_task(&mut output, task, &queue.tasks, &component.path);
                }
                for task in awaiting {
                    render_attention_task(&mut output, task, &queue.tasks, &component.path);
                }
                if queue.tasks.iter().any(|task| {
                    matches!(
                        task.status,
                        TaskStatus::Blocked | TaskStatus::AwaitingDecision | TaskStatus::InProgress
                    )
                }) && queue.tasks.iter().all(|task| {
                    task.status == TaskStatus::Completed || task.recovery_state.is_none()
                }) {
                    let argument = decisions::component_argument(&component.path);
                    let _ = writeln!(
                        output,
                        "\n**Preview retry for all unfinished tasks:** `kvist recover {argument} task --all`."
                    );
                }
            }
            Err(error) => {
                let _ = write!(
                    output,
                    "\n**Task progress unavailable:** {}\n",
                    literal(&error.to_string())
                );
            }
        }
        if let Some(reason) = execution {
            let _ = writeln!(output, "\n**Execution unavailable:** {}", literal(&reason));
        }
        for (task, reason) in run.contract_holds {
            let _ = writeln!(
                output,
                "\n**Contract test held: {}**\n\n{}",
                literal(&task),
                fence(&reason, "text")
            );
        }
        for (task, reason) in run.handoff_holds {
            let _ = writeln!(
                output,
                "\n**Verification handoff held: {}**\n\n{}",
                literal(&task),
                fence(&reason, "text")
            );
        }
        if let Some(checkpoint) = run.checkpoint {
            render_checkpoint(&mut output, &checkpoint, &component.path);
        }
        if component.state != ComponentState::Current {
            let command = match component.state {
                ComponentState::Stale => format!(
                    "kvist component accept {}",
                    crate::task_commands::decisions::component_argument(&component.path)
                ),
                ComponentState::Blocked => "kvist help task-states".to_owned(),
                _ => "kvist doctor; kvist repair --dry-run".to_owned(),
            };
            let _ = write!(
                output,
                "\n**Next Step:** review the reported state, then `{command}`.\n"
            );
        }
    }
    output
}

pub(super) fn render_summary(inspection: &ProjectInspection, unfinished: bool) -> String {
    let mut output = render_context(inspection, false);
    output.push_str(
        "\n## Components\n\nState describes the artifacts; next actions reflect known run blockers.\n\n\
         | Component | State | Artifacts | Tasks | Next action |\n| --- | --- | --- | --- | --- |\n",
    );
    let mut count = 0;
    let execution_policy = std::cell::OnceCell::new();
    for component in &inspection.components {
        let queue = read_component_queue(inspection, component);
        let execution = execution_blocker(
            inspection,
            component,
            queue.as_ref().ok(),
            &execution_policy,
        );
        let run = run_inspection(inspection, component, queue.as_ref().ok());
        if unfinished
            && execution.is_none()
            && run.checkpoint.is_none()
            && is_finished(component, queue.as_ref().ok())
        {
            continue;
        }
        count += 1;
        let valid = component
            .artifacts
            .iter()
            .filter(|artifact| artifact.state == ComponentArtifactState::Valid)
            .count();
        let argument = crate::task_commands::decisions::component_argument(&component.path);
        let mut next = format!("kvist status {argument}");
        let progress = match queue {
            Ok(queue) => {
                let QueueTaskFacts {
                    total,
                    completed,
                    ready_count,
                    in_progress,
                    blocked,
                    awaiting,
                    ..
                } = queue_task_facts(&queue, &run);
                // Done components state it; ready work is a count, not a list.
                let mut progress = if total > 0 && completed == total {
                    format!("all done ({completed}/{total})")
                } else {
                    format!("{ready_count} ready of {total}")
                };
                if in_progress > 0 {
                    let _ = write!(progress, "; {in_progress} in-progress");
                }
                if !blocked.is_empty() {
                    let _ = write!(progress, "; {} blocked", blocked.len());
                }
                if !awaiting.is_empty() {
                    let _ = write!(progress, "; {} awaiting-decision", awaiting.len());
                }
                if completed > 0 && completed < total {
                    let _ = write!(progress, "; {completed} completed");
                }
                if let Some(reason) = &execution {
                    next = format!("Execution unavailable: {}; {next}", first_line(reason));
                    if let Some(blocker) = run
                        .checkpoint
                        .as_ref()
                        .filter(|blocker| blocker.blocks_run())
                    {
                        next.push_str("; ");
                        next.push_str(&checkpoint_summary(blocker));
                    }
                } else if let Some(blocker) = run
                    .checkpoint
                    .as_ref()
                    .filter(|blocker| blocker.blocks_run())
                {
                    next = format!("{}; {next}", checkpoint_summary(blocker));
                } else if let Some(task) = next_dispatch_task(&queue, &run) {
                    match ready_command(inspection, component, task.public_id()) {
                        Some(command) => next = format!("{} — {command}", task.public_id()),
                        None => next = format!("next: {}", task.public_id()),
                    }
                } else if dependency_ready(&queue).next().is_some() {
                    next = format!("No dispatchable task; {next}");
                } else {
                    next = format!("No ready task; {next}");
                }
                if let Some(notice) = run
                    .checkpoint
                    .as_ref()
                    .filter(|notice| !notice.blocks_run())
                {
                    next.push_str("; ");
                    next.push_str(&checkpoint_summary(notice));
                }
                if let Some(notice) = contract_hold_summary(&run) {
                    next.push_str("; ");
                    next.push_str(&notice);
                }
                if let Some(notice) = handoff_hold_summary(&run) {
                    next.push_str("; ");
                    next.push_str(&notice);
                }
                progress
            }
            Err(error) => {
                next = format!("Execution unavailable; {next}");
                format!("unavailable: {error}")
            }
        };
        // A component whose artifacts are all valid needs no per-artifact
        // column detail; only issue counts are reported.
        let artifacts = if valid == component.artifacts.len() {
            "all valid".to_owned()
        } else {
            format!("{valid}/{} valid", component.artifacts.len())
        };
        let _ = writeln!(
            output,
            "| {} | {} | {artifacts} | {} | {} |",
            literal(&component.path.display().to_string()),
            component.state.name(),
            literal(&progress),
            literal(&next),
        );
    }
    if count == 0 {
        output.push_str("\nNo components match this report's filters or project discovery.\n");
    }
    output.push_str("\nUse `kvist status COMPONENT` for component details or `kvist status --details` for all component details.\n");
    output
}

fn ready_command(
    inspection: &ProjectInspection,
    component: &ComponentInspection,
    task: &str,
) -> Option<String> {
    if inspection.state != ProjectState::Current
        || !crate::task_commands::runnable_component(component)
    {
        return None;
    }
    let argument = crate::task_commands::decisions::component_argument(&component.path);
    Some(if component.state == ComponentState::Blocked {
        format!("kvist task run {argument}")
    } else {
        format!("kvist task run {argument} {task}")
    })
}

/// Renders one blocked or awaiting-decision task as an attention section:
/// its recorded reason, the exact next command, and the retry preview.
fn render_attention_task(output: &mut String, task: &Task, tasks: &[Task], component: &Path) {
    let label = super::bark::status_label(task.status);
    let heading = if task.item.is_some() {
        format!(
            "{} — {}",
            literal(task.public_id()),
            crate::task_queue::visible_status(task, label)
        )
    } else {
        format!("{label}: {}", literal(task.public_id()))
    };
    let path = if component.as_os_str().is_empty() {
        ".".to_owned()
    } else {
        component.display().to_string()
    };
    let reason = task
        .blocked_reason
        .as_deref()
        .unwrap_or("no reason recorded");
    let _ = write!(output, "\n### {heading}\n\n{}\n\n", fence(reason, "text"));
    if let Some(next) = super::bark::next_command_for(task, tasks, &path) {
        let _ = writeln!(output, "**Next:**\n\n{}", fence(&next, "sh"));
    }
    if task.recovery_state.is_none() {
        let retry = crate::task_commands::task_retry_command(component, task.public_id());
        let _ = writeln!(output, "\n**Retry without accepting:** `{retry}`.");
    }
}

fn render_checkpoint(output: &mut String, blocker: &CheckpointBlocker, component: &Path) {
    let _ = write!(output, "\n### {}\n\n", checkpoint_label(blocker));
    match blocker {
        CheckpointBlocker::UnassignedItem { task_id } => {
            let _ = writeln!(output, "**Unassigned task:** {}", literal(task_id));
        }
        CheckpointBlocker::DirtyBaseline { paths } => {
            const MAX_DISPLAYED_PATHS: usize = 20;
            output.push_str(
                "The task is dependency-ready, but a new automated checkpoint needs a clean baseline in this scope. No task has to be changed or discarded.\n\n\
                 | Repository path | Local changes |\n| --- | --- |\n",
            );
            for path in paths.iter().take(MAX_DISPLAYED_PATHS) {
                let _ = writeln!(
                    output,
                    "| {} | {} |",
                    literal(&path.path),
                    checkpoint_path_state(path.staged, path.worktree)
                );
            }
            if paths.len() > MAX_DISPLAYED_PATHS {
                let _ = writeln!(
                    output,
                    "\nShowing {MAX_DISPLAYED_PATHS} of {} paths. Use `kvist --json status {}` for the full list.",
                    paths.len(),
                    decisions::component_argument(component)
                );
            } else {
                let arguments = paths
                    .iter()
                    .map(|path| decisions::shell_token(&path.path))
                    .collect::<Vec<_>>()
                    .join(" ");
                let _ = writeln!(
                    output,
                    "\n**Inspect from the project root:**\n\n{}",
                    fence(
                        &format!(
                            "git --literal-pathspecs status --short -- {arguments}\n\
                         git --literal-pathspecs diff --cached -- {arguments}\n\
                         git --literal-pathspecs diff -- {arguments}"
                        ),
                        "sh"
                    )
                );
            }
        }
        CheckpointBlocker::DefinitionMismatch {
            ledger,
            active_item,
        } => {
            let _ = writeln!(output, "**Retained ledger:** {}", literal(ledger));
            if let Some(item) = active_item {
                let _ = writeln!(output, "\n**Active item:** {}", literal(item));
                let _ = writeln!(
                    output,
                    "\nUse `tasks {} --all` to inspect task states, or `kvist task log {} TASK_ID` for the latest log under a public task ID.",
                    decisions::component_argument(component),
                    decisions::component_argument(component)
                );
            }
        }
        CheckpointBlocker::DirtyPublishingCheckout { reason }
        | CheckpointBlocker::Unavailable { reason }
        | CheckpointBlocker::RetainedRecovery { reason } => {
            let _ = writeln!(output, "{}", literal(reason));
        }
        CheckpointBlocker::PendingCheckpoint { commit } => {
            let _ = writeln!(output, "**Prepared commit:** {}", literal(commit));
        }
        CheckpointBlocker::Deferred => {}
    }
    let prefix = if blocker.blocks_run() {
        "**Next step:** "
    } else {
        ""
    };
    let _ = writeln!(
        output,
        "\n{prefix}{}",
        checkpoint_guidance(blocker, component)
    );
}
