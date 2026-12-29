//! Markdown status projection: the human rendering of the canonical
//! status value built by [`crate::status::render_status_value`].
//! The rendering uses tables and Mermaid diagrams; it carries the
//! same information as the JSON/YAML encodings of that value, never
//! a different dataset.

use std::fmt::Write;
use std::path::Path;

use crate::presentation::{fence, literal};
use crate::project_state::ProjectInspection;

/// Renders the canonical status value as Markdown: the human
/// rendering of exactly the data `render_status_value` produces.
///
/// Level 1 and 2 (non-verbose) render the component table and the
/// summary's attention items, plus a Mermaid state diagram of the
/// component states. Verbose (detail) renders the `detail` record:
/// per-component artifacts, revalidation causes, holds, and
/// checkpoints. The Markdown never adds data the value does not
/// carry and never drops data it does: every field of the value is
/// rendered, and collections are rendered in full except where a
/// deliberate summary replaces rows with a count plus a drill-down
/// command (the level-1/2 task lists point at `status COMPONENT`
/// and `status COMPONENT TASK`, which expose the full rows).
pub(crate) fn render_status_markdown(
    inspection: &ProjectInspection,
    only_documents: bool,
    only_impls: bool,
    unfinished: bool,
    verbose: bool,
    scoped: bool,
) -> String {
    let value = crate::status::render_status_value(
        inspection,
        only_documents,
        only_impls,
        unfinished,
        verbose,
        scoped,
    );
    if verbose {
        return render_detail_markdown(&value);
    }
    render_summary_markdown(&value)
}

/// Renders the non-verbose status value: header, component table,
/// Mermaid state diagram, unfinished tasks (level 2), and attention.
fn render_summary_markdown(value: &serde_json::Value) -> String {
    let mut output = format!(
        "# Project Status\n\n**Project:** {}  \n**State:** {}\n\n",
        literal(value["project_path"].as_str().unwrap_or("")),
        literal(value["project_state"].as_str().unwrap_or("")),
    );
    if let Some(root) = value["component_root"].as_str() {
        let _ = writeln!(output, "**Component root:** `{}`\n", literal(root));
    }
    let summary = &value["summary"];
    let rows = summary["components"].as_array().cloned().unwrap_or_default();
    if rows.is_empty() {
        output.push_str("No components match this report's filters or project discovery.\n");
    } else {
        output.push_str("| Component | State | Done | Ready | In progress | Stuck | Ask | Next |\n");
        output.push_str("| --- | --- | --- | --- | --- | --- | --- | --- |\n");
        for row in &rows {
            let done = format!(
                "{}/{}",
                row["completed"].as_u64().unwrap_or(0),
                row["total"].as_u64().unwrap_or(0)
            );
            // A dependency-ready task behind an execution blocker is
            // not dispatchable: the ready cell says `dep` instead of
            // a count, so the table never implies runnable work.
            let ready = if row["ready_count"].as_u64().unwrap_or(0) > 0
                && !row["execution_blocker"].is_null()
            {
                "dep".to_owned()
            } else {
                row["ready_count"].as_u64().unwrap_or(0).to_string()
            };
            // The value carries the next task id; Markdown renders
            // the dispatch command when the component is dispatchable
            // (no execution blocker and no checkpoint hold).
            let next = row["next"].as_str().map(|task| {
                if row["execution_blocker"].is_null() && row["checkpoint"].is_null() {
                    format!("{task} — `kvist task run {}`", row["path"].as_str().unwrap_or(""))
                } else {
                    task.to_owned()
                }
            }).unwrap_or_else(|| "-".to_owned());
            let _ = writeln!(
                output,
                "| {} | {} | {} | {} | {} | {} | {} | {} |",
                literal(row["path"].as_str().unwrap_or("")),
                literal(row["state"].as_str().unwrap_or("")),
                done,
                ready,
                row["in_progress"].as_u64().unwrap_or(0),
                row["stuck_count"].as_u64().unwrap_or(0),
                row["ask_count"].as_u64().unwrap_or(0),
                literal(&next),
            );
        }
        output.push('\n');
        let diagram = status_diagram(&rows);
        if !diagram.is_empty() {
            output.push_str(&diagram);
        }
        // Execution blockers and checkpoint holds are part of the
        // row data; render them as their own section so the table
        // stays scannable. The full disposition text is level 3 /
        // `--verbose` material, exactly as in the JSON value.
        let mut blockers = String::new();
        for row in &rows {
            if let Some(blocker) = row["execution_blocker"].as_object() {
                let _ = writeln!(
                    blockers,
                    "- **{}**: {} ({})",
                    literal(row["path"].as_str().unwrap_or("")),
                    literal(blocker["label"].as_str().unwrap_or("")),
                    literal(blocker["kind"].as_str().unwrap_or("")),
                );
            }
            if let Some(checkpoint) = row["checkpoint"].as_object() {
                // Level 1 carries the checkpoint as a short label;
                // level 2 carries the structured blocker plus its
                // guidance. Both are the same record, rendered at
                // the depth the value carries.
                let label = match checkpoint["blocker"].as_str() {
                    Some(label) => label.to_owned(),
                    None => checkpoint_label_from_value(&checkpoint["blocker"]),
                };
                let _ = writeln!(
                    blockers,
                    "- **{}**: {}{}",
                    literal(row["path"].as_str().unwrap_or("")),
                    literal(&label),
                    checkpoint
                        .get("guidance")
                        .and_then(serde_json::Value::as_str)
                        .map(|guidance| format!(" — {}", literal(guidance)))
                        .unwrap_or_default(),
                );
            }
        }
        if !blockers.is_empty() {
            output.push_str("**Execution blockers and checkpoints**\n\n");
            output.push_str(&blockers);
            output.push('\n');
        }
    }
    if let Some(tasks) = rows
        .iter()
        .find_map(|row| row["tasks"].as_array())
        .filter(|tasks| !tasks.is_empty())
    {
        output.push_str("**Unfinished tasks**\n\n| Task | State | Reason |\n| --- | --- | --- |\n");
        for task in tasks {
            let _ = writeln!(
                output,
                "| {} | {} | {} |",
                literal(task["task"].as_str().unwrap_or("")),
                literal(task["state"].as_str().unwrap_or("")),
                literal(task["reason"].as_str().unwrap_or("")),
            );
        }
        output.push('\n');
    }
    if let Some(attention) = summary["attention"].as_array()
        .filter(|items| !items.is_empty())
    {
        output.push_str("**Attention**\n\n| Component | Task | State | Reason | Next |\n");
        output.push_str("| --- | --- | --- | --- | --- |\n");
        for item in attention {
            let _ = writeln!(
                output,
                "| {} | {} | {} | {} | {} |",
                literal(item["component"].as_str().unwrap_or("")),
                literal(item["task"].as_str().unwrap_or("")),
                literal(item["state"].as_str().unwrap_or("")),
                literal(item["reason"].as_str().unwrap_or("")),
                literal(item["next"].as_str().unwrap_or("")),
            );
        }
        output.push('\n');
    }
    output
}

/// The short label for a structured checkpoint blocker, mirroring
/// `checkpoint_label` over the serialized representation.
fn checkpoint_label_from_value(blocker: &serde_json::Value) -> String {
    match blocker["kind"].as_str().unwrap_or("") {
        "unassigned_item" => format!(
            "Checkpoint blocked: unassigned task ({})",
            blocker["task_id"].as_str().unwrap_or("")
        ),
        "dirty_baseline" => "Checkpoint blocked: local edits".to_owned(),
        "dirty_publishing_checkout" => "Dispatch blocked: dirty publishing checkout".to_owned(),
        "definition_mismatch" => "Checkpoint blocked: task definitions changed".to_owned(),
        "pending_checkpoint" => "Checkpoint blocked: publication pending".to_owned(),
        "retained_recovery" => "Retained run needs checkpoint recovery".to_owned(),
        "deferred" => "Checkpoint deferred until component completion".to_owned(),
        _ => "Checkpoint inspection unavailable".to_owned(),
    }
}

/// A Mermaid state diagram of the component states, one node per
/// component, grouped by state. Components in a healthy state are
/// shown plain; components needing attention are highlighted so the
/// diagram reads at a glance. Uses only the row's `path` and
/// `state` — the same fields as the table above.
fn status_diagram(rows: &[serde_json::Value]) -> String {
    let mut ids: Vec<String> = Vec::new();
    let mut lines: Vec<String> = Vec::new();
    for row in rows {
        let path = row["path"].as_str().unwrap_or("");
        let state = row["state"].as_str().unwrap_or("");
        let id = format!("C{}", ids.len());
        ids.push(id.clone());
        let label = if path.is_empty() { ".".to_owned() } else { path.to_owned() };
        let label = label.replace(['"', '<', '>', '|'], " ");
        let node = format!("{id}[{label} — {state}]");
        lines.push(if state == "current" {
            node
        } else {
            format!("{node}:::attention")
        });
    }
    if lines.is_empty() {
        return String::new();
    }
    let mut diagram = String::from("```mermaid\nflowchart LR\n    Project[Project]\n");
    for (id, line) in ids.iter().zip(lines) {
        let _ = writeln!(diagram, "    {line}");
        let _ = writeln!(diagram, "    Project --> {id}");
    }
    diagram.push_str("    classDef attention fill:#3b2f2f,stroke:#e06c75,color:#e06c75\n```\n\n");
    diagram
}

/// Renders the verbose `detail` record: per-component artifacts,
/// revalidation causes, execution blockers, holds, and checkpoints.
fn render_detail_markdown(value: &serde_json::Value) -> String {
    let mut output = format!(
        "# Project Status\n\n**Project:** {}  \n**State:** {}\n\n",
        literal(value["project_path"].as_str().unwrap_or("")),
        literal(value["project_state"].as_str().unwrap_or("")),
    );
    let detail = &value["detail"];
    if let Some(artifacts) = detail["root_artifacts"].as_array()
        .filter(|items| !items.is_empty())
    {
        output.push_str("## Project documents\n\n| Artifact | Status |\n| --- | --- |\n");
        for artifact in artifacts {
            let _ = writeln!(
                output,
                "| {} | {} |",
                literal(artifact["path"].as_str().unwrap_or("")),
                literal(artifact["status"].as_str().unwrap_or("")),
            );
        }
        output.push('\n');
    }
    for (label, key) in [("Diagnostic", "root_diagnostic"), ("Discovery error", "discovery_error")] {
        if let Some(diagnostic) = detail[key].as_str() {
            let _ = writeln!(output, "**{label}:** {}\n", literal(diagnostic));
        }
    }
    if let Some(guidance) = detail["guidance"].as_str().filter(|text| !text.is_empty()) {
        let _ = writeln!(output, "**Guidance:** {}\n", literal(guidance));
    }
    if let Some(toolchain) = detail["toolchain"].as_object() {
        let state = match toolchain["available"].as_bool() {
            Some(true) => "ready",
            Some(false) => "blocked",
            None => "offline admission required",
        };
        let _ = writeln!(
            output,
            "**Rust verification:** {} ({})\n",
            literal(toolchain["channel"].as_str().unwrap_or("not pinned")),
            state
        );
        if let Some(diagnostic) = toolchain["diagnostic"].as_str() {
            let _ = writeln!(output, "**Toolchain diagnostic:** {}\n", literal(diagnostic));
        }
    }
    if let Some(conversion) = detail["conversion"].as_object() {
        let _ = writeln!(
            output,
            "**Conversion state:** {}\n",
            literal(conversion["state"].as_str().unwrap_or(""))
        );
        if let Some(diagnostic) = conversion["diagnostic"].as_str() {
            let _ = writeln!(output, "**Conversion diagnostic:** {}\n", literal(diagnostic));
        }
    }
    for component in detail["components"].as_array().cloned().unwrap_or_default() {
        let path = component["path"].as_str().unwrap_or("");
        let display = if path.is_empty() { "." } else { path };
        let state = component["state"].as_str().unwrap_or("");
        let _ = writeln!(
            output,
            "## Component: {}\n\n**State:** {}\n",
            literal(display),
            literal(state),
        );
        // The next step is derived from the state, not stored data:
        // a stale component is re-accepted after review, a blocked
        // one is resolved task by task.
        if state != "current" {
            let command = match state {
                "stale" => format!(
                    "kvist component accept {}",
                    crate::task_commands::decisions::component_argument(
                        std::path::Path::new(display)
                    )
                ),
                "blocked" => "kvist help task-states".to_owned(),
                _ => "kvist doctor; kvist repair --dry-run".to_owned(),
            };
            let _ = writeln!(
                output,
                "**Next Step:** review the reported state, then `{command}`.\n"
            );
        }
        if let Some(artifacts) = component["artifacts"].as_array()
            .filter(|items| !items.is_empty())
        {
            output.push_str("| Artifact | State |\n| --- | --- |\n");
            for artifact in artifacts {
                let _ = writeln!(
                    output,
                    "| {} | {} |",
                    literal(artifact["path"].as_str().unwrap_or("")),
                    literal(artifact["state"].as_str().unwrap_or("")),
                );
            }
            output.push('\n');
        }
        if let Some(causes) = component["revalidation_causes"].as_array()
            .filter(|items| !items.is_empty())
        {
            output.push_str("### Changed documents\n\n| Document | Kind | Expected | Observed |\n| --- | --- | --- | --- |\n");
            for cause in causes {
                let _ = writeln!(
                    output,
                    "| {} | {} | {} | {} |",
                    literal(cause["path"].as_str().unwrap_or("")),
                    literal(cause["kind"].as_str().unwrap_or("")),
                    literal(cause["expected_revision"].as_str().unwrap_or("")),
                    literal(cause["observed_revision"].as_str().unwrap_or("")),
                );
            }
            output.push('\n');
            // The diff hint is derived from the cause's path plus
            // the component's directory (component_root + path),
            // naming the exact file under review.
            let component_dir = match (
                value["detail"]["component_root"].as_str(),
                path,
            ) {
                (Some(root), component) if root != "." && component != "." => {
                    format!("{root}/{component}")
                }
                (Some(root), _) if root != "." => root.to_owned(),
                (_, component) if component != "." => component.to_owned(),
                _ => String::new(),
            };
            for cause in causes {
                let document = cause["path"].as_str().unwrap_or("");
                let argument = if document
                    .chars()
                    .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '/' | '.' | '_' | '-'))
                    && !document.starts_with("..")
                {
                    if component_dir.is_empty() {
                        document.to_owned()
                    } else {
                        format!("{component_dir}/{document}")
                    }
                } else {
                    crate::task_commands::decisions::component_argument(
                        &std::path::PathBuf::from(&component_dir).join(document),
                    )
                };
                let _ = writeln!(
                    output,
                    "**Review under Git:**\n\n{}\n",
                    fence(&format!("git diff HEAD -- {argument}"), "sh")
                );
            }
        }
        if let Some(blockers) = component["recovery_blockers"].as_array()
            .filter(|items| !items.is_empty())
        {
            output.push_str("**Recovery placeholders:**\n\n");
            for blocker in blockers {
                let _ = writeln!(output, "- {}", literal(blocker.as_str().unwrap_or("")));
            }
            output.push('\n');
        }
        if let Some(attention) = component["attention"].as_array()
            .filter(|items| !items.is_empty())
        {
            output.push_str("### Attention\n\n| Task | State | Reason | Next |\n| --- | --- | --- | --- |\n");
            for item in attention {
                let _ = writeln!(
                    output,
                    "| {} | {} | {} | {} |",
                    literal(item["task"].as_str().unwrap_or("")),
                    literal(item["state"].as_str().unwrap_or("")),
                    literal(item["reason"].as_str().unwrap_or("")),
                    literal(item["next"].as_str().unwrap_or("")),
                );
            }
            output.push('\n');
        }
        if let Some(missing) = component["design_structure_drift"].as_array()
            .filter(|items| !items.is_empty())
        {
            let shown = if missing.len() > 5 {
                format!(
                    "{} (and {} more)",
                    missing[..5].iter().map(|item| item.as_str().unwrap_or("")).collect::<Vec<_>>().join(", "),
                    missing.len() - 5
                )
            } else {
                missing.iter().map(|item| item.as_str().unwrap_or("")).collect::<Vec<_>>().join(", ")
            };
            let _ = writeln!(
                output,
                "**DESIGN.md internal-structure drift:** not listed: {}. Update DESIGN.md or remove the module.\n",
                literal(&shown)
            );
        }
        if let Some(blocker) = component["execution_blocker"].as_object() {
            let _ = writeln!(
                output,
                "**Execution unavailable:** {} ({})\n",
                literal(blocker["detail"].as_str().unwrap_or("")),
                literal(blocker["kind"].as_str().unwrap_or(""))
            );
        }
        if let Some(checkpoint) = component["checkpoint"].as_object() {
            render_checkpoint_value(&mut output, checkpoint, std::path::Path::new(path));
        }
        if let Some(holds) = component["contract_holds"].as_object() {
            for (task, reason) in holds {
                let _ = writeln!(
                    output,
                    "**Contract test held: {}**\n\n{}",
                    literal(task),
                    fence(reason.as_str().unwrap_or(""), "text")
                );
            }
        }
        if let Some(holds) = component["handoff_holds"].as_object() {
            for (task, reason) in holds {
                let _ = writeln!(
                    output,
                    "**Verification handoff held: {}**\n\n{}",
                    literal(task),
                    fence(reason.as_str().unwrap_or(""), "text")
                );
            }
        }
    }
    output
}

/// Renders one serialized checkpoint blocker from the `detail`
/// record, including its guidance. Mirrors `render_checkpoint`
/// over the structured representation.
fn render_checkpoint_value(output: &mut String, checkpoint: &serde_json::Map<String, serde_json::Value>, _component: &Path) {
    let blocker = &checkpoint["blocker"];
    let kind = blocker["kind"].as_str().unwrap_or("");
    let title = match kind {
        "unassigned_item" => format!("Checkpoint blocked: unassigned task ({})", blocker["task_id"].as_str().unwrap_or("")),
        "dirty_baseline" => "Checkpoint blocked: local edits".to_owned(),
        "dirty_publishing_checkout" => "Dispatch blocked: dirty publishing checkout".to_owned(),
        "definition_mismatch" => "Checkpoint blocked: task definitions changed".to_owned(),
        "pending_checkpoint" => "Checkpoint blocked: publication pending".to_owned(),
        "retained_recovery" => "Retained run needs checkpoint recovery".to_owned(),
        "deferred" => "Checkpoint deferred until component completion".to_owned(),
        _ => "Checkpoint inspection unavailable".to_owned(),
    };
    let _ = writeln!(output, "### {}\n", literal(&title));
    match kind {
        "unassigned_item" => {
            let _ = writeln!(output, "**Unassigned task:** {}\n", literal(blocker["task_id"].as_str().unwrap_or("")));
        }
        "dirty_baseline" => {
            output.push_str("| Repository path | Local changes |\n| --- | --- |\n");
            for path in blocker["paths"].as_array().cloned().unwrap_or_default() {
                let state = match (path["staged"].as_bool().unwrap_or(false), path["worktree"].as_bool().unwrap_or(false)) {
                    (true, true) => "staged and worktree",
                    (true, false) => "staged",
                    (false, true) => "worktree",
                    (false, false) => "unchanged",
                };
                let _ = writeln!(output, "| {} | {} |", literal(path["path"].as_str().unwrap_or("")), state);
            }
            output.push('\n');
        }
        "definition_mismatch" => {
            let _ = writeln!(output, "**Retained ledger:** {}\n", literal(blocker["ledger"].as_str().unwrap_or("")));
            if let Some(item) = blocker["active_item"].as_str() {
                let _ = writeln!(output, "**Active item:** {}\n", literal(item));
            }
        }
        "pending_checkpoint" => {
            let _ = writeln!(output, "**Prepared commit:** {}\n", literal(blocker["commit"].as_str().unwrap_or("")));
        }
        "dirty_publishing_checkout" | "unavailable" | "retained_recovery" => {
            if let Some(reason) = blocker["reason"].as_str() {
                let _ = writeln!(output, "{}\n", literal(reason));
            }
        }
        _ => {}
    }
    if let Some(guidance) = checkpoint["guidance"].as_str() {
        let _ = writeln!(output, "**Next step:** {}\n", literal(guidance));
    }
}

