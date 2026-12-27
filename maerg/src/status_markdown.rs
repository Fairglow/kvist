//! Markdown status projection; native status formats remain in `status`.

use std::fmt::Write;
use std::path::Path;

use crate::presentation::{fence, literal};
use crate::project_state::{
    self, ComponentArtifactState, ComponentInspection, ComponentState, ProjectInspection,
    ProjectState,
};
use crate::status::{
    ExecutionBlocker, QueueTaskFacts, checkpoint_guidance, checkpoint_label, checkpoint_path_state,
    checkpoint_summary, dependency_ready, execution_blocker, is_finished, queue_task_facts,
    read_component_queue, run_inspection,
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
    render_details(inspection, only_documents, only_impls, unfinished, false)
}

pub(super) fn render_component(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
) -> String {
    render_details(inspection, only_documents, only_impls, unfinished, true)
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

fn render_context(inspection: &ProjectInspection, scoped: bool) -> String {
    let mut output = format!(
        "# Project Status\n\n**Project:** {}  \n**State:** {}\n\n",
        literal(&inspection.project_dir.display().to_string()),
        inspection.state.name()
    );
    // Valid root artifacts need no attention: only issues are listed, and
    // the exhaustive artifact listing belongs to `kvist validate`.
    let issues: Vec<_> = project_state::project_artifacts(inspection, scoped)
        .filter(|artifact| !artifact.is_valid() || artifact.is_blocked())
        .collect();
    if !issues.is_empty() {
        output.push_str("## Project documents\n\n| Artifact | State |\n| --- | --- |\n");
        for artifact in issues {
            let _ = writeln!(
                output,
                "| {} | {} |",
                literal(&artifact.path),
                literal(&artifact.status)
            );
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
    for artifact in project_state::tracking_artifacts(inspection, scoped)
        .filter_map(vcs_issue)
        .take(MAX_VCS_ISSUES_DISPLAYED)
    {
        let _ = writeln!(output, "\n**VCS artifact:** {}", literal(&artifact));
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

/// Whether a DESIGN.md "Internal structure" section lists a
/// top-level module. A listing counts when the section names the
/// module by its path (`src/runtime/`, `src/agent.rs`, `src/agent`)
/// or by its backticked bare name in an area table
/// (`` `task_commands` ``). Bare prose mentions do not count: the
/// word "runtime" appears in almost every design, and crediting it
/// would hide exactly the drift this lint exists to surface.
fn design_mentions_module(section: &str, name: &str) -> bool {
    let lower = section.to_ascii_lowercase();
    let stem = name.trim_end_matches(".rs").to_ascii_lowercase();
    lower.contains(&format!("src/{stem}")) || lower.contains(&format!("`{stem}`"))
}

/// DESIGN.md drift lint: a top-level `src/<name>.rs` file or
/// `src/<name>/` directory that is not mentioned at all in the
/// DESIGN.md "Internal structure" section. This catches whole
/// subsystems that grew without a design update (for example
/// `src/runtime/` in sav, which existed for months before its
/// DESIGN.md listed it), while leaving fine-grained listings —
/// area tables, directory groups — to the component's own style.
fn design_structure_drift(component_dir: &Path) -> Option<Vec<String>> {
    let design = std::fs::read_to_string(component_dir.join("DESIGN.md")).ok()?;
    let section = design
        .split("## Internal structure")
        .nth(1)?
        .split("\n## ")
        .next()
        .unwrap_or_default();
    let src = component_dir.join("src");
    let mut missing = Vec::new();
    let entries = std::fs::read_dir(&src).ok()?;
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let is_module = entry.path().is_file()
            && name.ends_with(".rs")
            && name != "main.rs"
            && name != "lib.rs";
        let is_dir = entry.path().is_dir();
        if (is_module || is_dir) && !design_mentions_module(section, &name) {
            missing.push(format!("src/{name}"));
        }
    }
    (!missing.is_empty()).then(|| {
        missing.sort();
        missing
    })
}

fn render_details(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
    scoped: bool,
) -> String {
    let mut output = render_context(inspection, scoped);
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
        if let Some(issue) = &component.context_issue {
            let _ = writeln!(output, "\n**Parent context:** {}", literal(issue));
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
        if let Some(blocker) = execution {
            let _ = writeln!(
                output,
                "\n**Execution unavailable:** {}",
                literal(blocker.detail())
            );
        }
        // DESIGN.md internal-structure drift: modules present in
        // `src/` but absent from the DESIGN.md listing. Advisory
        // and capped: the documents stay valid, but a compliance
        // review should not have to rediscover the topology.
        // Render only the first few entries so a long tail of
        // small helper modules does not drown the report.
        if !only_impls {
            let component_dir =
                inspection
                    .project_dir
                    .join(crate::project_state::component_relative_dir(
                        inspection,
                        &component.path,
                    ));
            if let Some(missing) = design_structure_drift(&component_dir) {
                let shown = if missing.len() > 5 {
                    format!(
                        "{} (and {} more)",
                        missing[..5].join(", "),
                        missing.len() - 5
                    )
                } else {
                    missing.join(", ")
                };
                let _ = writeln!(
                    output,
                    "\n**DESIGN.md internal-structure drift:** not listed: {}. Update DESIGN.md or remove the module.",
                    literal(&shown)
                );
            }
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

pub(crate) fn render_summary(
    inspection: &ProjectInspection,
    unfinished: bool,
    scoped: bool,
    explicit_project: bool,
) -> String {
    let mut output = format!(
        "# Project Status\n\n**Project:** {} ({})\n\n",
        literal(&inspection.project_dir.display().to_string()),
        inspection.state.name()
    );
    let project_arg = if explicit_project {
        format!(
            " {}",
            decisions::shell_token(&inspection.project_dir.to_string_lossy())
        )
    } else {
        String::new()
    };
    let project_validate = format!("kvist validate{project_arg}");
    let doctor = format!("kvist doctor{project_arg}");
    let repair = format!(
        "Inspect the repair preview with {}.",
        inline_command(&format!("kvist repair --dry-run{project_arg}"))
    );
    let mut issues = String::new();
    for artifact in project_state::project_artifacts(inspection, scoped) {
        if !artifact.is_valid() || artifact.is_blocked() {
            let reason = format!("{}: {}", artifact.path, brief(&artifact.status));
            let action = if inspection.state == ProjectState::Uninitialized {
                format!(
                    "Initialize with {}.",
                    inline_command(&format!("kvist init{project_arg}"))
                )
            } else if artifact.is_blocked() {
                "Resolve the intent placeholders.".to_owned()
            } else if artifact.status.starts_with("unsupported version") {
                "Use a Kvist version that supports this artifact.".to_owned()
            } else {
                repair.clone()
            };
            issue(&mut issues, "Project", &reason, &project_validate, &action);
        }
    }
    for (label, diagnostic, action) in [
        (
            "Project directory",
            &inspection.root_diagnostic,
            "Select a real project directory.",
        ),
        (
            "Component discovery",
            &inspection.discovery_error,
            "Check the configured component root and discovery limits.",
        ),
    ] {
        if let Some(reason) = diagnostic {
            issue(
                &mut issues,
                label,
                &brief(reason),
                &project_validate,
                action,
            );
        }
    }
    if scoped
        && inspection.state != ProjectState::Current
        && issues.is_empty()
        && inspection
            .artifacts
            .iter()
            .any(|artifact| !artifact.is_valid())
    {
        issue(
            &mut issues,
            "Project",
            "project artifact health prevents dispatch",
            &project_validate,
            &repair,
        );
    }
    if let Some(toolchain) = &inspection.toolchain
        && toolchain.available == Some(false)
    {
        issue(
            &mut issues,
            "Rust verification",
            &brief(
                toolchain
                    .diagnostic
                    .as_deref()
                    .unwrap_or("toolchain unavailable"),
            ),
            &doctor,
            "Make the configured toolchain available.",
        );
    }
    if let Some(diagnostic) = &inspection.vcs.diagnostic
        && inspection.state == ProjectState::Current
        && inspection.discovery_error.is_none()
    {
        issue(
            &mut issues,
            "Tracking",
            &brief(&inspection.vcs.summary),
            &project_validate,
            &literal(&brief(diagnostic)),
        );
    }
    for artifact in project_state::tracking_artifacts(inspection, scoped) {
        if matches!(
            artifact.state,
            VcsArtifactState::Tracked | VcsArtifactState::Missing
        ) {
            continue;
        }
        let label = artifact.path.display().to_string();
        let action = match artifact.state {
            VcsArtifactState::Ignored => "Review the ignore rule before tracking this artifact.",
            VcsArtifactState::Unknown => "Resolve the VCS diagnostic before relying on tracking.",
            _ => "Track the artifact after reviewing it.",
        };
        issue(
            &mut issues,
            &label,
            artifact.state.description(),
            &project_validate,
            action,
        );
    }
    // Compact, very short columns to save space and make the overview easy to
    // digest: `ready` (dispatchable count), `stuck` (blocked count), `ask`
    // (awaiting-decision count), and the next ready task. A finished component
    // shows `done` (all work complete, so no count is needed) rather than a
    // redundant "2/2" tally — the count is superfluous once everything is done.
    output.push_str("| Component | State | ready | stuck | ask | Next |\n| --- | --- | --- | --- | --- | --- |\n");
    let mut count = 0;
    let execution_policy = std::cell::OnceCell::new();
    let mut policy_reported = false;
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
        let path = component.path.to_string_lossy();
        let locator = component_locator(inspection, &component.path);
        let argument = decisions::component_argument(&locator);
        let validate = format!("kvist validate --component {argument}{project_arg}");
        let doctor = format!("kvist doctor --component {argument}{project_arg}");
        let tasks = if explicit_project {
            doctor.clone()
        } else {
            format!("kvist tasks {argument} --all")
        };
        let mut next = String::new();
        for artifact in &component.artifacts {
            let action = match artifact.state {
                ComponentArtifactState::Valid => continue,
                ComponentArtifactState::Blocked => "Resolve the recovery placeholders.",
                ComponentArtifactState::Missing => "Restore or create the required artifact.",
                ComponentArtifactState::Invalid => "Correct the reported artifact error.",
                ComponentArtifactState::UnsupportedVersion => {
                    "Use a Kvist version that supports this artifact."
                }
            };
            issue(
                &mut issues,
                &path,
                &format!("{} is {}", artifact.path, artifact.state.name()),
                &validate,
                action,
            );
        }
        if let Some(reason) = &component.context_issue {
            issue(
                &mut issues,
                &path,
                &brief(reason),
                &validate,
                "Restore the immediate-parent contract context.",
            );
        }
        for parent in &component.recovery_blockers {
            if !component
                .artifacts
                .iter()
                .any(|artifact| artifact.path == parent)
            {
                issue(
                    &mut issues,
                    &path,
                    &format!("unresolved recovery placeholders in {parent}"),
                    &validate,
                    "Resolve the parent contract placeholders.",
                );
            }
        }
        let accept = if explicit_project {
            "Review the changes before accepting the component's intent.".to_owned()
        } else {
            format!(
                "Review the changes before {}.",
                inline_command(&format!("kvist component accept {argument}"))
            )
        };
        for cause in &component.revalidation_causes {
            issue(
                &mut issues,
                &path,
                &format!("{} changed since acceptance", cause.path),
                &validate,
                &accept,
            );
        }
        if component.state == ComponentState::Stale && component.revalidation_causes.is_empty() {
            issue(
                &mut issues,
                &path,
                "TODOS.yaml marks accepted intent stale",
                &validate,
                &accept,
            );
        }
        // Compact status cells for the overview table: `ready` (dispatchable
        // count), `stuck` (blocked count), and `ask` (awaiting-decision count).
        // Each is a very short value to save space and make the overview easy to
        // digest. A finished component (`done`) needs no counts: it is known to
        // be all-complete, so the tally is superfluous and only meaningful in the
        // component's detailed status.
        let (ready_cell, stuck_cell, ask_cell, ready_count_cell) = match &queue {
            Ok(queue) => {
                let QueueTaskFacts {
                    total,
                    completed,
                    ready_count,
                    in_progress,
                    blocked,
                    awaiting,
                    next: candidate,
                } = queue_task_facts(queue, &run);
                for task in blocked.iter().chain(&awaiting) {
                    let label = crate::task_queue::visible_status(
                        task,
                        crate::bark::status_label(task.status),
                    );
                    let reason = brief(
                        task.blocked_reason
                            .as_deref()
                            .unwrap_or("no reason recorded"),
                    );
                    let task_id = task.public_id();
                    let details = if explicit_project {
                        doctor.clone()
                    } else if task.status == TaskStatus::AwaitingDecision {
                        let locator_text = locator.to_string_lossy().into_owned();
                        format!(
                            "kvist decision {} show {}",
                            crate::task_commands::decisions::component_argument(
                                std::path::Path::new(&locator_text)
                            ),
                            crate::task_commands::decisions::shell_token(task_id)
                        )
                    } else {
                        crate::bark::blocked_decision_command(&locator.to_string_lossy(), task_id)
                    };
                    let action = if task.status == TaskStatus::AwaitingDecision {
                        "Review the options and record a decision."
                    } else {
                        "Resolve the blocker before retrying."
                    };
                    issue(
                        &mut issues,
                        &path,
                        &format!("{task_id} {label}: {reason}"),
                        &details,
                        action,
                    );
                }
                if let Some(task) = candidate.filter(|_| execution.is_none()) {
                    next = task.public_id().to_owned();
                    if !explicit_project
                        && let Some(command) =
                            ready_command(inspection, component, task.public_id())
                    {
                        let _ = write!(next, " - {command}");
                    }
                }
                if total == 0 {
                    // No tasks: the ready cell carries the "No tasks" signal so
                    // the overview still communicates that this component has no
                    // work, while stuck/ask are empty (nothing to count).
                    (
                        "No tasks".to_owned(),
                        "-".to_owned(),
                        "-".to_owned(),
                        "-".to_owned(),
                    )
                } else if completed == total {
                    // Done: all work is complete, so no counts are needed. The
                    // tally is superfluous here (it is known to be "all"); the
                    // count belongs only in the component's detailed status.
                    (
                        "done".to_owned(),
                        "-".to_owned(),
                        "-".to_owned(),
                        "-".to_owned(),
                    )
                } else {
                    let ready_cell = if ready_count > 0
                        && (execution.is_some()
                            || !run.contract_holds.is_empty()
                            || !run.handoff_holds.is_empty()
                            || run
                                .checkpoint
                                .as_ref()
                                .is_some_and(CheckpointBlocker::blocks_run))
                    {
                        "dep".to_string()
                    } else {
                        format!("{ready_count}")
                    };
                    let stuck_cell = format!("{}", blocked.len());
                    let ask_cell = format!("{}", awaiting.len());
                    if ready_count == 0
                        && blocked.is_empty()
                        && awaiting.is_empty()
                        && in_progress == 0
                    {
                        issue(
                            &mut issues,
                            &path,
                            "unfinished work has no ready task",
                            &tasks,
                            "Review task dependencies.",
                        );
                    }
                    (ready_cell, stuck_cell, ask_cell, ready_count.to_string())
                }
            }
            Err(error) => {
                if component.artifacts.iter().any(|artifact| {
                    artifact.path == "TODOS.yaml" && artifact.state == ComponentArtifactState::Valid
                }) {
                    issue(
                        &mut issues,
                        &path,
                        &brief(&error.to_string()),
                        &validate,
                        "Check that the task queue is readable.",
                    );
                }
                (
                    "-".to_owned(),
                    "-".to_owned(),
                    "-".to_owned(),
                    "-".to_owned(),
                )
            }
        };
        match execution {
            Some(ExecutionBlocker::Policy { detail, tracking }) if !policy_reported => {
                let explanation = if tracking {
                    "durable artifact tracking is incomplete".to_owned()
                } else {
                    brief(&detail)
                };
                issue(
                    &mut issues,
                    "Project",
                    &format!("Execution unavailable: {explanation}"),
                    if tracking { &project_validate } else { &doctor },
                    if tracking {
                        "Review project-wide tracking before running."
                    } else {
                        "Resolve the execution policy prerequisites before running."
                    },
                );
                policy_reported = true;
            }
            Some(ExecutionBlocker::Fence {
                subject, archive, ..
            }) => {
                let action = if archive && !explicit_project {
                    format!(
                        "Preview recovery with {}.",
                        inline_command(&crate::task_commands::attempt_archive_command(&locator))
                    )
                } else {
                    "Check the retained run state before attempting recovery.".to_owned()
                };
                issue(
                    &mut issues,
                    &path,
                    &format!("Execution unavailable: {}", brief(&subject)),
                    &doctor,
                    &action,
                );
            }
            // A prerequisite blocker is exactly the case the user asked to
            // explain: dependency-ready tasks exist but nothing can progress,
            // so nothing is really ready. The summary names the cause and the
            // remediation instead of silently swallowing it.
            Some(ExecutionBlocker::Prerequisite(detail)) => {
                issue(
                    &mut issues,
                    &path,
                    &format!(
                        "Execution unavailable: {}; {} tasks ready but nothing can progress. If nothing can progress, nothing is really ready.",
                        brief(&detail),
                        ready_count_cell
                    ),
                    &doctor,
                    "Resolve the reported prerequisite before running; `kvist doctor` names the exact cause.",
                );
            }
            // The guard above reports the Policy blocker once; a second
            // occurrence within the same summary adds nothing.
            Some(ExecutionBlocker::Policy { .. }) => {}
            None => {}
        }
        for (task, reason) in &run.contract_holds {
            issue(
                &mut issues,
                &path,
                &format!("Contract test held: {task}: {}", brief(reason)),
                &doctor,
                "Review the failed verification before retrying.",
            );
        }
        for (task, reason) in &run.handoff_holds {
            issue(
                &mut issues,
                &path,
                &format!("Verification handoff held: {task}: {}", brief(reason)),
                &doctor,
                "Restore the required evidence or inputs before retrying.",
            );
        }
        if let Some(blocker) = &run.checkpoint {
            let action = match blocker {
                CheckpointBlocker::UnassignedItem { .. } => {
                    "Review the task's delivery item assignment."
                }
                CheckpointBlocker::DirtyBaseline { .. }
                | CheckpointBlocker::DirtyPublishingCheckout { .. } => {
                    "Review local edits; keep intended changes before retrying."
                }
                CheckpointBlocker::Deferred => "Ready work can continue.",
                _ => "Review the retained state before choosing a recovery action.",
            };
            let mut reason = checkpoint_summary(blocker);
            if let CheckpointBlocker::Unavailable { reason: detail }
            | CheckpointBlocker::RetainedRecovery { reason: detail } = blocker
            {
                let _ = write!(reason, ": {}", brief(detail));
            }
            issue(&mut issues, &path, &reason, &doctor, action);
        }
        let _ = writeln!(
            output,
            "| {} | {} | {} | {} | {} | {} |",
            literal(&path),
            component.state.name(),
            literal(&ready_cell),
            literal(&stuck_cell),
            literal(&ask_cell),
            literal(&next),
        );
    }
    if count == 0 {
        output.push_str("\nNo components match this report's filters or project discovery.\n");
    }
    if !issues.is_empty() {
        output.push_str("\n**Attention**\n\n");
        output.push_str(&issues);
    }
    output
}

fn brief(reason: &str) -> String {
    let first = reason
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("");
    let mut chars = first.chars();
    let mut brief: String = chars.by_ref().take(140).collect();
    if chars.next().is_some() {
        brief.push_str("...");
    }
    brief
}

fn inline_command(details: &str) -> String {
    let details = crate::presentation::sanitize(&details.replace(['\r', '\n'], " "));
    let longest = details.split(|c| c != '`').map(str::len).max().unwrap_or(0);
    let ticks = "`".repeat(longest + 1);
    let padding = if longest > 0 { " " } else { "" };
    format!("{ticks}{padding}{details}{padding}{ticks}")
}

fn issue(output: &mut String, scope: &str, reason: &str, details: &str, action: &str) {
    let _ = writeln!(
        output,
        "- **{}**: {}; details: {}. {action}",
        literal(scope),
        literal(reason),
        inline_command(details)
    );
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
    let argument = decisions::component_argument(&component_locator(inspection, &component.path));
    Some(if component.state == ComponentState::Blocked {
        format!("kvist task run {argument}")
    } else {
        format!("kvist task run {argument} {task}")
    })
}

fn component_locator(inspection: &ProjectInspection, path: &Path) -> std::path::PathBuf {
    // The CLI strips a configured root prefix. Escape that ambiguity when the
    // component itself begins with the same prefix.
    if let Some(root) = &inspection.component_root
        && root != Path::new(".")
        && path.starts_with(root)
    {
        root.join(path)
    } else {
        path.to_owned()
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn design_mentions_module_matches_listings_not_prose() {
        let section = "- `src/runtime/`: host-neutral runtime.\n\
                       - `src/agent`: agent integration.\n\
                       | Area | Modules |\n| `task_commands`, `sandbox` | queue |\n\
                       The runtime talks to the model.";
        assert!(design_mentions_module(section, "runtime"));
        assert!(design_mentions_module(section, "agent.rs"));
        assert!(design_mentions_module(section, "task_commands"));
        assert!(!design_mentions_module(section, "wizard"));
        // Prose mentions of a stem do not count as a listing.
        assert!(!design_mentions_module(
            "The runtime talks to the model.",
            "runtime"
        ));
    }

    #[test]
    fn design_structure_drift_reports_unlisted_modules() {
        let root = tempfile::TempDir::new().unwrap();
        std::fs::create_dir(root.path().join("src")).unwrap();
        std::fs::write(root.path().join("src/lib.rs"), "").unwrap();
        std::fs::write(root.path().join("src/known.rs"), "").unwrap();
        std::fs::create_dir(root.path().join("src/unlisted")).unwrap();
        std::fs::write(
            root.path().join("DESIGN.md"),
            "# Design\n\n## Internal structure\n\n- `src/known.rs`: known.\n\n## Next\n",
        )
        .unwrap();
        assert_eq!(
            design_structure_drift(root.path()),
            Some(vec!["src/unlisted".to_owned()])
        );
        // A component without a DESIGN.md reports nothing.
        assert_eq!(design_structure_drift(&root.path().join("missing")), None);
    }
}
