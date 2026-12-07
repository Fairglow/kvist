//! Markdown status projection; native status formats remain in `status`.

use std::fmt::Write;
use std::path::Path;

use crate::presentation::{fence, literal};
use crate::project_state::{
    ComponentArtifactState, ComponentInspection, ComponentState, ProjectInspection, ProjectState,
};
use crate::status::{
    checkpoint_guidance, checkpoint_label, checkpoint_path_state, checkpoint_summary,
    contract_hold_summary, dependency_ready, execution_blocker, first_line, handoff_hold_summary,
    is_finished, next_dispatch_task, read_component_queue, run_inspection,
};
use crate::task_commands::{CheckpointBlocker, decisions};
use crate::task_queue::TaskStatus;

/// Presents inspection and bounded queue facts as Markdown.
pub fn render(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    render_details(inspection, only_documents, only_impls, unfinished, true)
}

pub(super) fn render_component(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    render_details(inspection, only_documents, only_impls, unfinished, false)
}

fn render_context(
    inspection: &ProjectInspection,
    project_details: bool,
    vcs_details: bool,
) -> String {
    let mut output = format!(
        "# Project Status\n\n**Project:** {}  \n**State:** {}\n\n",
        literal(&inspection.project_dir.display().to_string()),
        inspection.state.name()
    );
    if project_details
        || inspection
            .artifacts
            .iter()
            .any(|artifact| !artifact.is_valid())
    {
        output.push_str("## Project documents\n\n| Artifact | State |\n| --- | --- |\n");
        for artifact in &inspection.artifacts {
            if project_details || !artifact.is_valid() {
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
    let _ = write!(output, "\n**VCS:** {}\n", literal(&inspection.vcs.summary));
    if let Some(diagnostic) = &inspection.vcs.diagnostic {
        let _ = writeln!(output, "\n**VCS diagnostic:** {}", literal(diagnostic));
    }
    if vcs_details && !inspection.vcs.artifacts.is_empty() {
        output.push_str("\n| VCS artifact | Tracking |\n| --- | --- |\n");
        for artifact in &inspection.vcs.artifacts {
            let _ = writeln!(
                output,
                "| {} | {} |",
                literal(&artifact.path.display().to_string()),
                artifact.state.description()
            );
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
    if let Ok(config) = crate::config::load(&inspection.project_dir) {
        let shelving = if config.task_run.detached_shelves {
            "enabled in project policy (requires current approval and no retained shared-checkout run)"
        } else {
            "off in project policy"
        };
        let _ = writeln!(output, "\n**Detached task shelves:** {shelving}");
    }
    output
}

fn render_details(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
    project_details: bool,
) -> String {
    let mut output = render_context(inspection, project_details, true);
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
        let _ = write!(
            output,
            "\n## Component: {}\n\n**State:** {}\n\n| Artifact | State |\n| --- | --- |\n",
            literal(&path),
            component.state.name()
        );
        for artifact in &component.artifacts {
            if only_impls && artifact.path != "IMPL.md"
                || only_documents
                    && !matches!(
                        artifact.path,
                        "REQUIREMENTS.md" | "CONTRACT.md" | "DESIGN.md"
                    )
            {
                continue;
            }
            let _ = writeln!(
                output,
                "| {} | {} |",
                literal(artifact.path),
                artifact.state.name()
            );
        }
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
                let visible = crate::task_queue::current_phases(&queue.tasks);
                let done = visible
                    .iter()
                    .filter(|task| task.status == crate::task_queue::TaskStatus::Completed)
                    .count();
                let _ = write!(
                    output,
                    "\n**Task progress:** {done}/{} completed\n",
                    visible.len()
                );
                for status in [
                    crate::task_queue::TaskStatus::Blocked,
                    crate::task_queue::TaskStatus::AwaitingDecision,
                    crate::task_queue::TaskStatus::InProgress,
                ] {
                    let count = visible.iter().filter(|task| task.status == status).count();
                    if count > 0 {
                        let _ =
                            writeln!(output, "\n- {count} {}", super::bark::status_label(status));
                    }
                }
                if let Some(next) = next_dispatch_task(&queue, &run)
                    && execution.is_none()
                {
                    let next = next.public_id();
                    let _ = writeln!(output, "\n**Next ready:** {}", literal(next));
                    if let Some(command) = ready_command(inspection, component, next) {
                        if component.state == ComponentState::Blocked {
                            let _ = writeln!(
                                output,
                                "\n**Continue independent work:** `{command}`. Blocked tasks remain paused."
                            );
                        } else {
                            let _ = writeln!(output, "\n**Next command:** `{command}`");
                        }
                    }
                } else if let Some(next) = dependency_ready(&queue).next() {
                    let _ = writeln!(
                        output,
                        "\n**Dependency-ready, not dispatchable:** {}. See diagnostics below before starting work.",
                        literal(next.public_id()),
                    );
                } else {
                    output.push_str("\n**Next ready:** no ready task; inspect blockers/dependencies or review completed work.\n");
                }
                for task in visible {
                    if let Some(reason) = &task.blocked_reason {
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
                        let _ = write!(output, "\n### {heading}\n\n{}\n\n", fence(reason, "text"));
                        if let Some(next) = super::bark::next_command_for(task, &queue.tasks, &path)
                        {
                            let _ = writeln!(output, "**Next:**\n\n{}", fence(&next, "sh"));
                        }
                        if task.recovery_state.is_none() {
                            let retry = crate::task_commands::task_retry_command(
                                &component.path,
                                task.public_id(),
                            );
                            let _ = writeln!(output, "\n**Retry without accepting:** `{retry}`.");
                        }
                    }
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
    let mut output = render_context(inspection, false, false);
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
                let visible = crate::task_queue::current_phases(&queue.tasks);
                let completed = visible
                    .iter()
                    .filter(|task| task.status == TaskStatus::Completed)
                    .count();
                let mut progress = format!("{completed}/{} completed", visible.len());
                for status in [
                    TaskStatus::InProgress,
                    TaskStatus::Blocked,
                    TaskStatus::AwaitingDecision,
                ] {
                    let count = visible.iter().filter(|task| task.status == status).count();
                    if count > 0 {
                        let _ = write!(progress, "; {count} {}", super::bark::status_label(status));
                    }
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
                } else if let Some(task) = next_dispatch_task(&queue, &run)
                    && let Some(command) = ready_command(inspection, component, task.public_id())
                {
                    next = command;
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
        let _ = writeln!(
            output,
            "| {} | {} | {valid}/{} valid | {} | {} |",
            literal(&component.path.display().to_string()),
            component.state.name(),
            component.artifacts.len(),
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
        CheckpointBlocker::Detached { shelves, .. } => {
            for shelf in shelves {
                let _ = writeln!(
                    output,
                    "- **{}**: {}",
                    literal(&shelf.label()),
                    literal(&shelf.reason)
                );
                if let Some(command) = &shelf.recovery {
                    let _ = writeln!(output, "\n  Preview: {}", literal(command));
                }
            }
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
