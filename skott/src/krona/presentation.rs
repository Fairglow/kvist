use std::{fmt::Write, io};

use serde_json::Value;

pub(super) fn markdown(value: &Value) -> io::Result<String> {
    blad::presentation::markdown_document(value, &[])
}

pub(super) fn tool_read(tool: &str, args: &Value, result: &Value) -> io::Result<String> {
    let parameters = if args.as_object().is_some_and(|args| args.is_empty()) {
        "No parameters; used the tool defaults.".to_owned()
    } else {
        blad::presentation::yaml_document(args)?
    };
    let equivalent = equivalent(tool, args)
        .map(|command| format!("**Equivalent CLI:** {}\n\n", inline(&command)))
        .unwrap_or_default();
    let result = blad::presentation::yaml_document(result)?;
    Ok(format!(
        "# Tool read: {}\n\n{equivalent}## Parameters\n\n{parameters}\n\n## Result\n\n{result}",
        inline(tool),
    ))
}

pub(super) fn detail(tool: &str, args: &Value, payload: &Value) -> io::Result<String> {
    let mut body = format!("# {}\n\n", title(tool));
    if let Some(command) = equivalent(tool, args) {
        writeln!(body, "**Equivalent CLI:** {}\n", inline(&command)).map_err(io::Error::other)?;
    }
    let data = payload.get("data").unwrap_or(payload);
    if tool == "kvist.status" && data["items"].is_array() {
        let rows = data["items"].as_array().into_iter().flatten();
        let summary: Vec<_> = rows
            .clone()
            .map(|row| {
                serde_json::json!({
                    "path": row["path"], "state": row["state"],
                    "ready": row["ready_count"], "done": row["completed"],
                    "blocked": row["stuck_count"], "decisions": row["ask_count"],
                })
            })
            .collect();
        body.push_str(&markdown(&serde_json::json!({
            "project_state": data["project_state"], "total_count":data["total_count"],
            "components":summary,
        }))?);
        for row in rows {
            let path = row["path"].as_str().unwrap_or("unknown");
            if row["queue_available"] == false {
                writeln!(
                    body,
                    "- {}: queue unavailable; counts are unknown.",
                    inline(path)
                )
                .map_err(io::Error::other)?;
            } else if let Some(next) = row["next"].as_str() {
                writeln!(body, "- {} next: {}", inline(path), inline(next))
                    .map_err(io::Error::other)?;
            }
            if let Some(blocker) = row["execution_blocker"]["label"].as_str() {
                writeln!(body, "- {} execution: {}", inline(path), inline(blocker))
                    .map_err(io::Error::other)?;
            }
        }
    } else {
        body.push_str(&markdown(data)?);
    }
    if matches!(tool, "kvist.task_get" | "sovra.get") {
        dependencies(data, &mut body);
    }
    if payload["next_cursor"].is_string() {
        body.push_str(
            "\n**More results:** use `:next` on this tab. `:refresh` restarts the list.\n",
        );
    }
    Ok(body)
}

pub(super) fn title(tool: &str) -> &'static str {
    match tool {
        "kvist.status" => "Project status",
        "kvist.task_get" => "Task details",
        "kvist.run_get" => "Run observation",
        "kvist.document_resolve" => "Document reference",
        "kvist.file_read" => "Project file page",
        "sovra.list" => "Decision inbox",
        "sovra.get" => "Decision details",
        "forma.list" => "Open proposals",
        "forma.get" => "Proposal details",
        _ => "Tool result",
    }
}

fn equivalent(tool: &str, args: &Value) -> Option<String> {
    let component = args["component"].as_str().map(token);
    let task = args["task_id"].as_str().map(token);
    let id = args["id"].as_str().map(token);
    match tool {
        "kvist.status" => {
            Some(component.map_or_else(|| "kvist status".into(), |c| format!("kvist status {c}")))
        }
        "kvist.task_get" => Some(format!("kvist status {} {}", component?, task?)),
        "sovra.list" => None, // CLI `decision show` can register a shortcut.
        "sovra.get" => None,
        "forma.list" => Some(component.map_or_else(
            || "kvist proposal list".into(),
            |c| format!("kvist proposal list --component {c}"),
        )),
        "forma.get" => Some(format!("kvist proposal show {}", id?)),
        _ => None,
    }
}

fn token(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

pub(super) fn command_line(arguments: &[String]) -> String {
    std::iter::once("kvist".to_owned())
        .chain(arguments.iter().map(|arg| {
            if !arg.is_empty()
                && arg
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"/_.=-:".contains(&b))
            {
                arg.clone()
            } else {
                token(arg)
            }
        }))
        .collect::<Vec<_>>()
        .join(" ")
}

pub(super) fn inline(text: &str) -> String {
    let mut text = crate::error::terminal_text(text).replace(['\n', '\t'], " ");
    // Markdown code span delimiters must not occur inside the span.
    let ticks = "`".repeat(text.split(|ch| ch != '`').map(str::len).max().unwrap_or(0) + 1);
    text = format!("{ticks} {text} {ticks}");
    text
}

fn dependencies(data: &Value, markdown: &mut String) {
    let Some(task) = data["task_id"].as_str() else {
        return;
    };
    let dependencies: Vec<_> = data["depends_on"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if dependencies.is_empty() {
        return;
    }
    let _ = write!(
        markdown,
        "\n## Dependencies\n\n{} depends on ",
        inline(task)
    );
    for (index, dependency) in dependencies.iter().enumerate() {
        if index > 0 {
            markdown.push_str(", ");
        }
        markdown.push_str(&inline(dependency));
    }
    markdown.push_str(".\n");
    // Mermaid labels use only characters supported by Blad's simple parser;
    // retain exact identifiers in the text alternative above.
    let label = |raw: &str| {
        raw.chars()
            .take(45)
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || "-_ /.:".contains(ch) {
                    ch
                } else {
                    '?'
                }
            })
            .collect::<String>()
    };
    if dependencies.len() <= 5 {
        let _ = writeln!(
            markdown,
            "\n```mermaid\nflowchart LR\n    T[{}]",
            label(task)
        );
        for (index, dependency) in dependencies.iter().enumerate() {
            let _ = writeln!(markdown, "    D{index}[{}] --> T", label(dependency));
        }
        markdown.push_str("```\n");
    }
}
