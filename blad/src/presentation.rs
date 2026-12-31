//! Projection of application output without changing its native representation.

use std::fmt;
use std::io::{self, IsTerminal, Write};

use serde_json::Value;

use crate::{MarkdownRenderer, RenderOptions};

/// Recognizes a complete bare JSON object or array, or any JSON value in a
/// standalone `json` fence. Other text is left to the Markdown renderer.
pub fn json_value(source: &str) -> Option<Value> {
    let source = source.trim();
    let json = if source.starts_with(['{', '[']) {
        source
    } else {
        let (opening, rest) = source.split_once('\n')?;
        let delimiter = opening.chars().next().filter(|c| matches!(c, '`' | '~'))?;
        let length = opening.chars().take_while(|&c| c == delimiter).count();
        if length < 3 || !opening[length..].trim().eq_ignore_ascii_case("json") {
            return None;
        }
        let (json, closing) = rest.rsplit_once('\n')?;
        let closing = closing.trim();
        if closing.len() < length || !closing.chars().all(|c| c == delimiter) {
            return None;
        }
        json
    };
    serde_json::from_str(json).ok()
}

/// Wraps content in a Markdown fence that cannot be closed by the content.
/// Pass a trusted Markdown fence language, such as `log` or `text`.
///
/// The result is always terminated by a newline. Concatenating two fences
/// without one would merge the first fence's closing delimiter with the
/// second fence's opening delimiter into a single longer run (for example
/// ````````yaml+markdown``), flipping fence pairing for the rest of the
/// document and corrupting everything that follows it.
pub fn fenced(source: &str, language: &str) -> String {
    let length = source
        .split(|c| c != '`')
        .map(str::len)
        .max()
        .unwrap_or(0)
        .saturating_add(1)
        .max(3);
    let delimiter = "`".repeat(length);
    let newline = if source.ends_with('\n') { "" } else { "\n" };
    format!("{delimiter}{language}\n{source}{newline}{delimiter}\n")
}

/// Builds a Markdown block for embedding a structured response in a
/// transcript. Use [`RenderOptions::yaml_markdown_fields`], or the
/// multi-line heuristic [`RenderOptions::yaml_markdown_multiline`],
/// to opt prose in.
///
/// # Errors
///
/// Returns an error if the value cannot be serialized as YAML.
pub fn yaml_document(value: &Value) -> io::Result<String> {
    let yaml = serde_yaml::to_string(value).map_err(io::Error::other)?;
    Ok(fenced(&yaml, "yaml+markdown"))
}

/// Builds a Markdown block embedding a structured response as a
/// `json` fence. The fence is rendered by Blad's own JSON
/// projection: with no prose selection it stays a literal JSON
/// block, and the named fields / multi-line heuristic are honoured
/// only when a renderer with them is used. Use this for the
/// `json` output format so the value stays parseable text while
/// still going through Blad.
///
/// # Errors
///
/// Returns an error if the value cannot be serialized as JSON.
pub fn json_document(value: &Value) -> io::Result<String> {
    let json = serde_json::to_string(value).map_err(io::Error::other)?;
    Ok(fenced(&json, "json"))
}

/// Builds a Markdown document for the `markdown` output format:
/// a generic, lossless-in-content projection of a structured
/// value.
///
/// Objects become headings (one level deeper per nesting), scalar
/// fields become a definition list, arrays of objects become
/// tables, and named prose fields (see `fields`) are lifted out
/// and rendered as Markdown prose. Nothing is added that the
/// value does not carry and nothing is dropped: a value with no
/// prose fields still renders every key and value. A command
/// with its own richer Markdown rendering (tables, Mermaid) uses
/// that instead; this is the generic fallback for values without
/// one, and it is what a shell uses when it only has the
/// canonical JSON value.
pub fn markdown_document(value: &Value, fields: &[&str]) -> io::Result<String> {
    let mut document = String::new();
    render_markdown_value(value, None, 1, fields, &mut document)?;
    if document.is_empty() {
        document.push_str(&serde_yaml::to_string(value).map_err(io::Error::other)?);
    }
    Ok(document)
}

fn render_markdown_value(
    value: &Value,
    key: Option<&str>,
    depth: usize,
    fields: &[&str],
    document: &mut String,
) -> io::Result<()> {
    match value {
        Value::Object(object) => {
            if let Some(key) = key {
                if !document.is_empty() {
                    // One blank line before the heading: scalar items
                    // already end in a newline, so add one more; a
                    // document ending in two newlines needs none.
                    if document.ends_with('\n') && !document.ends_with("\n\n") {
                        document.push('\n');
                    } else if !document.ends_with('\n') {
                        document.push_str("\n\n");
                    }
                }
                document.push_str(&format!("{} {}\n", "#".repeat(depth.min(6)), key));
            }
            // Prose fields first, as Markdown, then the rest as
            // structure: prose is the part a human reads.
            for (field, field_value) in object {
                if fields.contains(&field.as_str()) && field_value.is_string() {
                    if !document.is_empty() {
                        document.push_str("\n\n");
                    }
                    document.push_str(&format!(
                        "{} {}\n\n{}",
                        "#".repeat(depth.min(6)),
                        field,
                        field_value.as_str().unwrap_or_default()
                    ));
                }
            }
            // Scalar fields render as one tight list block, not one
            // block per field: consecutive scalar fields join with a
            // single newline, and a structured field (object or
            // array) breaks the run. Only the first item of a run
            // is separated from what precedes it.
            let mut first_scalar = true;
            for (field, field_value) in object {
                if fields.contains(&field.as_str()) && field_value.is_string() {
                    continue;
                }
                if field_value.is_object() || field_value.is_array() {
                    first_scalar = true;
                    render_markdown_field(field, field_value, depth, fields, document)?;
                } else {
                    if first_scalar && !document.is_empty() {
                        document.push_str("\n\n");
                    }
                    document.push_str(&format!(
                        "- **{field}:** {}\n",
                        scalar_markdown(field_value)
                    ));
                    first_scalar = false;
                }
            }
        }
        Value::Array(items) => {
            if items.iter().all(|item| item.is_object()) && !items.is_empty() {
                render_object_table(items, depth, fields, document);
            } else {
                for item in items {
                    render_markdown_value(item, key, depth, fields, document)?;
                }
            }
        }
        _ => {
            if let Some(key) = key {
                if !document.is_empty() {
                    document.push_str("\n\n");
                }
                document.push_str(&format!("- **{key}:** {}\n", scalar_markdown(value)));
            } else {
                if !document.is_empty() {
                    document.push_str("\n\n");
                }
                document.push_str(&format!("{}\n", scalar_markdown(value)));
            }
        }
    }
    Ok(())
}

/// Column heading for a table cell, by source key. The canonical
/// keys stay machine-oriented (`ready_count`, `execution_blocker`);
/// the Markdown projection shortens them so the table reads at a
/// glance, keeping the meaning in a short word instead of a long
/// field name. Unknown keys fall back to the key itself.
fn column_heading(key: &str) -> String {
    match key {
        "completed" => "done",
        "ready_count" => "ready",
        "in_progress" => "active",
        "stuck_count" => "stuck",
        "ask_count" => "ask",
        "execution_blocker" => "blocker",
        "total" => "total",
        other => other,
    }
    .to_owned()
}

/// Whether a column is worth printing at all: a column every row
/// leaves empty or null carries no information, and an all-empty
/// column only wastes vertical space. A column present on some
/// rows is kept, with `-` for the rows that lack it.
fn column_has_data(items: &[&serde_json::Map<String, Value>], key: &str) -> bool {
    items.iter().any(|object| match object.get(key) {
        Some(Value::Null) => false,
        Some(Value::String(text)) => !text.is_empty(),
        Some(Value::Array(values)) => !values.is_empty(),
        Some(_) => true,
        None => false,
    })
}

/// Preferred left-to-right order for table columns: identity first,
/// then state and counts, then the rest in key order. Canonical
/// maps iterate alphabetically, which would bury the identity
/// column; this keeps the table scannable.
const COLUMN_ORDER: &[&str] = &[
    "path",
    "component",
    "task",
    "state",
    "total",
    "completed",
    "ready_count",
    "in_progress",
    "stuck_count",
    "ask_count",
    "next",
    "execution_blocker",
    "checkpoint",
    "reason",
    "kind",
    "label",
    "title",
    "status",
];

fn column_rank(key: &str) -> (usize, String) {
    (
        COLUMN_ORDER
            .iter()
            .position(|known| *known == key)
            .unwrap_or(usize::MAX),
        key.to_owned(),
    )
}

/// Renders a homogeneous array of objects as one table. Columns use
/// the short headings from [`column_heading`]; a column whose
/// values are all empty or null is omitted entirely (it carries no
/// information). Every cell value is short: a cell never holds more
/// than [`CELL_MAX_CHARS`] characters, so a table stays an overview.
/// A long string value is truncated in its cell and its full text is
/// rendered as prose below the table (see [`table_cell`]); a
/// multi-line value is flattened to one line in the cell and kept
/// whole below. Object-valued cells never land in the table: the
/// cell shows a short summary and the full object is rendered as a
/// readable list right after the table, keyed by the row's identity
/// (its `path`, `task`, or `component` value, else its position).
/// `null` cells render as `-`, numbers and short strings verbatim,
/// and arrays as a comma-joined list of their scalars.
fn render_object_table(items: &[Value], _depth: usize, fields: &[&str], document: &mut String) {
    let objects: Vec<&serde_json::Map<String, Value>> = items
        .iter()
        .map(|item| item.as_object().expect("object table rows are objects"))
        .collect();
    let mut columns: Vec<String> = Vec::new();
    for object in &objects {
        for key in object.keys() {
            if !columns.contains(key) {
                columns.push(key.clone());
            }
        }
    }
    columns.sort_by_key(|key| column_rank(key));
    columns.retain(|key| column_has_data(&objects, key));
    // A `component` column that is the same on every row adds no
    // information: in a scoped report every row belongs to the one
    // component under inspection, so the column is dropped. Mixed
    // values keep the column, where it distinguishes rows.
    if columns.contains(&"component".to_owned())
        && objects.iter().all(|object| {
            object
                .get("component")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.is_empty() && text == first_component(&objects))
        })
    {
        columns.retain(|key| key != "component");
    }
    if !document.is_empty() {
        document.push_str("\n\n");
    }
    document.push_str(&format!(
        "| {} |\n|{}|\n",
        columns
            .iter()
            .map(|key| column_heading(key))
            .collect::<Vec<_>>()
            .join(" | "),
        columns.iter().map(|_| "---").collect::<Vec<_>>().join("|")
    ));
    let mut details: Vec<(String, &serde_json::Map<String, Value>)> = Vec::new();
    // Long string values truncated out of their cells, kept whole
    // below the table: (column heading, row label, full text).
    let mut overflows: Vec<(String, String, String)> = Vec::new();
    for (index, object) in objects.iter().enumerate() {
        let cells: Vec<String> = columns
            .iter()
            .map(|key| {
                object.get(key).map_or_else(
                    || "-".to_owned(),
                    |value| match value {
                        Value::Object(_) => {
                            let summary = object_summary(value);
                            if summary.is_empty() {
                                "-".to_owned()
                            } else {
                                short_cell(&summary)
                            }
                        }
                        Value::Array(items)
                            if !items.is_empty() && items.iter().all(Value::is_object) =>
                        {
                            format!("{} items", items.len())
                        }
                        Value::String(text) => {
                            let (cell, overflow) = table_cell(text);
                            if let Some(full) = overflow {
                                let label = object
                                    .get("path")
                                    .or_else(|| object.get("task"))
                                    .or_else(|| object.get("component"))
                                    .and_then(Value::as_str)
                                    .map(str::to_owned)
                                    .unwrap_or_else(|| format!("row {}", index + 1));
                                overflows.push((column_heading(key), label, full));
                            }
                            cell
                        }
                        other => scalar_markdown(other),
                    },
                )
            })
            .collect();
        document.push_str(&format!("| {} |\n", cells.join(" | ")));
        if object.values().any(|value| {
            value.is_object()
                || value
                    .as_array()
                    .is_some_and(|items| !items.is_empty() && items.iter().all(Value::is_object))
        }) {
            let label = object
                .get("path")
                .or_else(|| object.get("task"))
                .or_else(|| object.get("component"))
                .and_then(Value::as_str)
                .map(str::to_owned)
                .unwrap_or_else(|| format!("row {}", index + 1));
            details.push((label, object));
        }
    }
    // The full text of every truncated cell, as prose outside the
    // table: the table stays a short overview, the text stays
    // readable where it belongs.
    if !overflows.is_empty() {
        document.push_str("\n\n**Details**\n");
        for (heading, label, full) in &overflows {
            document.push_str(&format!("\n\n**{heading} — {label}**\n\n{full}"));
        }
    }
    for (label, object) in details {
        document.push_str("\n\n");
        document.push_str(&format!("**{}**\n\n", label));
        for (key, value) in object {
            if value.is_object() {
                render_nested_object(document, &column_heading(key), value, fields);
            } else if value
                .as_array()
                .is_some_and(|items| !items.is_empty() && items.iter().all(Value::is_object))
            {
                // An array of objects (the scoped `tasks` list, a
                // detail `attention` list) gets its own table under
                // the row it belongs to, not a JSON blob in a cell.
                document.push_str(&format!("**{}**\n\n", column_heading(key)));
                render_object_table(value.as_array().unwrap(), _depth, fields, document);
            }
        }
    }
}

/// The first row's `component` value, for the uniform-column check.
fn first_component<'a>(objects: &[&'a serde_json::Map<String, Value>]) -> &'a str {
    objects
        .first()
        .and_then(|object| object.get("component"))
        .and_then(Value::as_str)
        .unwrap_or("")
}

/// Maximum characters shown for one table cell. A table is an
/// overview: every field value in it is short and brief, and long
/// or structured text lives outside the table instead.
const CELL_MAX_CHARS: usize = 60;

/// Flattens a value to one line and caps it at [`CELL_MAX_CHARS`]
/// characters, marking a cut with `…`. Used for object summaries,
/// whose full object is already rendered below the table, so the
/// cut text is dropped rather than repeated.
fn short_cell(text: &str) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= CELL_MAX_CHARS {
        return flat.replace('|', "\\|");
    }
    let short: String = flat.chars().take(CELL_MAX_CHARS - 1).collect();
    format!("{}…", short.replace('|', "\\|"))
}

/// A string cell: short values render verbatim (flattened to one
/// line, `|` escaped); a value longer than [`CELL_MAX_CHARS`] is
/// truncated in the cell and returned whole as the second element,
/// so the caller can render it as prose below the table.
fn table_cell(text: &str) -> (String, Option<String>) {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.is_empty() {
        return ("-".to_owned(), None);
    }
    if flat.chars().count() <= CELL_MAX_CHARS {
        return (flat.replace('|', "\\|"), None);
    }
    let short: String = flat.chars().take(CELL_MAX_CHARS - 1).collect();
    (
        format!("{}…", short.replace('|', "\\|")),
        Some(text.to_owned()),
    )
}

/// One-line summary of an object-valued cell: its `label`, `state`,
/// or `kind` when present, else its first scalar value. Keeps the
/// table scannable without dumping a JSON blob into a cell.
fn object_summary(value: &Value) -> String {
    for key in ["label", "state", "kind"] {
        if let Some(text) = value
            .get(key)
            .and_then(Value::as_str)
            .filter(|text| !text.is_empty())
        {
            return text.to_owned();
        }
    }
    value
        .as_object()
        .into_iter()
        .flatten()
        .find_map(|(_, field)| match field {
            Value::String(text) if !text.is_empty() => Some(text.clone()),
            Value::Number(number) => Some(number.to_string()),
            Value::Bool(flag) => Some(flag.to_string()),
            _ => None,
        })
        .unwrap_or_default()
}

/// Renders one object-valued field as a readable bullet list under a
/// bold heading: `**blocker**` followed by `- label: …`, `- kind: …`
/// and so on, recursing one level for nested objects. Structured
/// checkpoint blockers keep their kind-specific fields (task, paths,
/// ledger, commit, reason) instead of collapsing to JSON.
fn render_nested_object(document: &mut String, heading: &str, value: &Value, fields: &[&str]) {
    let Some(object) = value.as_object() else {
        document.push_str(&format!("- **{heading}:** {}\n", scalar_markdown(value)));
        return;
    };
    document.push_str(&format!("**{heading}**\n\n"));
    for (key, field) in object {
        if field.is_object() {
            render_nested_object(document, &column_heading(key), field, fields);
        } else if field.is_array()
            && field
                .as_array()
                .is_some_and(|items| items.iter().any(|item| item.is_object()))
        {
            document.push_str(&format!("- **{key}:**\n\n"));
            for item in field.as_array().unwrap() {
                render_nested_object(document, &column_heading(key), item, fields);
            }
        } else {
            document.push_str(&format!(
                "- **{}:** {}\n",
                column_heading(key),
                scalar_markdown(field)
            ));
        }
    }
    let _ = fields;
}

fn render_markdown_field(
    field: &str,
    value: &Value,
    depth: usize,
    fields: &[&str],
    document: &mut String,
) -> io::Result<()> {
    match value {
        Value::Object(_) | Value::Array(_) => {
            render_markdown_value(value, Some(field), depth + 1, fields, document)
        }
        _ => {
            if !document.is_empty() {
                document.push_str("\n\n");
            }
            document.push_str(&format!("- **{field}:** {}\n", scalar_markdown(value)));
            Ok(())
        }
    }
}

/// A scalar as Markdown text: strings verbatim (single-line values
/// stay literal), `null` as `-`, arrays as a comma-joined list of
/// their scalars, and everything else as its JSON spelling. Objects
/// are never spelled as JSON here: callers route them to a list.
fn scalar_markdown(value: &Value) -> String {
    match value {
        Value::String(text) if !text.is_empty() => text.clone(),
        Value::String(_) | Value::Null => "-".to_owned(),
        Value::Array(items) => items
            .iter()
            .map(|item| match item {
                Value::String(text) => text.clone(),
                Value::Null => "-".to_owned(),
                Value::Array(_) | Value::Object(_) => item.to_string(),
                other => other.to_string(),
            })
            .collect::<Vec<_>>()
            .join(", "),
        other => other.to_string(),
    }
}

/// Renders human stdout, using plain output when redirected or when color
/// is disabled. This never opens a pager.
///
/// # Errors
///
/// Propagates rendering and stdout write errors.
pub fn write_stdout(source: &str, markdown_fields: &[&str]) -> io::Result<()> {
    stdout_renderer(markdown_fields).render_output(source, &mut io::stdout().lock())
}

/// Writes preformatted human stdout, such as command usage, as literal text.
///
/// # Errors
///
/// Propagates stdout write errors.
pub fn write_stdout_text(source: &str) -> io::Result<()> {
    MarkdownRenderer::with_options(RenderOptions::plain())
        .render_document(
            source,
            crate::syntax::DocumentSyntax::Plain,
            &mut io::stdout().lock(),
        )
        .map(|_| ())
}

/// A stdout writer for preformatted UTF-8 prompts. Each write preserves the
/// layout and does not add a newline or interpret Markdown.
pub struct StdoutText;

impl Write for StdoutText {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        write_stdout_text(std::str::from_utf8(bytes).map_err(io::Error::other)?)?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stdout().flush()
    }
}

/// Configures an application renderer for stdout. Other output policies can
/// construct a [`MarkdownRenderer`] directly.
pub fn stdout_renderer(markdown_fields: &[&str]) -> MarkdownRenderer {
    let styled = terminal_styling(&io::stdout());
    let options = if styled {
        RenderOptions::default()
    } else {
        RenderOptions::plain()
    };
    let mut renderer = MarkdownRenderer::with_options(RenderOptions {
        yaml_markdown_fields: markdown_fields
            .iter()
            .map(|&field| field.to_owned())
            .collect(),
        ..options
    });
    if styled && let Ok((width, _)) = crossterm::terminal::size() {
        renderer.set_width(Some(usize::from(width)));
    }
    renderer
}

fn terminal_styling(stream: &impl IsTerminal) -> bool {
    stream.is_terminal()
        && std::env::var_os("NO_COLOR").is_none()
        && std::env::var_os("TERM").is_none_or(|term| term != "dumb")
}

/// Writes an unconditional diagnostic through Blad's log renderer.
///
/// # Errors
///
/// Propagates rendering and stderr write errors.
pub fn write_stderr(message: fmt::Arguments<'_>) -> io::Result<()> {
    StderrLog.write_all(format!("{message}\n").as_bytes())
}

/// Reports a best-effort diagnostic. Use [`write_stderr`] when the caller can
/// propagate output errors.
pub fn diagnostic(message: fmt::Arguments<'_>) {
    if let Err(error) = write_stderr(message) {
        let _ = writeln!(io::stderr().lock(), "could not write diagnostic: {error}");
    }
}

/// Writes a best-effort formatted diagnostic through Blad's stderr log path.
#[macro_export]
macro_rules! diagnostic {
    () => {
        $crate::presentation::diagnostic(format_args!(""))
    };
    ($($args:tt)*) => {
        $crate::presentation::diagnostic(format_args!($($args)*))
    };
}

/// A stderr writer for UTF-8 log records, including tracing subscribers.
/// Each write is rendered as a log, never parsed as Markdown or JSON.
pub struct StderrLog;

impl Write for StderrLog {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let text = std::str::from_utf8(bytes).map_err(io::Error::other)?;
        let options = if terminal_styling(&io::stderr()) {
            RenderOptions::default()
        } else {
            RenderOptions::plain()
        };
        MarkdownRenderer::with_options(options).render_log(text, &mut io::stderr().lock())?;
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        io::stderr().flush()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn application_output_renders_json_as_yaml_with_only_selected_markdown() {
        let renderer = MarkdownRenderer::with_options(RenderOptions {
            yaml_markdown_fields: vec!["reason".into()],
            ..RenderOptions::plain()
        });
        let json = r#"{"outcome":"blocked","reason":"**Review**\n\n```mermaid\nflowchart LR\nA[Start] --> B[Done]\n```","path":"**literal**","count":3}"#;
        let block = fenced(json, "json");
        for source in [
            json.to_owned(),
            format!("## Outcome\n\n{block}\n\nNext."),
            block,
        ] {
            let mut bytes = Vec::new();
            renderer.render_output(&source, &mut bytes).unwrap();
            let text = String::from_utf8(bytes).unwrap();
            assert!(
                text.contains("outcome: blocked") && text.contains("count: 3"),
                "{text}"
            );
            assert!(
                text.contains("reason: |-") && text.contains("Review"),
                "{text}"
            );
            assert!(text.contains("Start") && text.contains("Done"), "{text}");
            assert!(text.contains("path: '**literal**'"), "{text}");
            assert!(
                !text.contains("**Review**") && !text.contains("flowchart LR"),
                "{text}"
            );
            assert!(!text.contains('\x1b'));
        }
    }

    #[test]
    fn prose_and_explicit_logs_have_distinct_rendering() {
        let renderer = MarkdownRenderer::with_options(RenderOptions::plain());
        let source = "WARN **literal**";
        let mut bytes = Vec::new();
        renderer.render_output(source, &mut bytes).unwrap();
        assert_eq!(String::from_utf8_lossy(&bytes).trim(), "WARN literal");
        bytes.clear();
        renderer
            .render_with_format(
                source,
                &crate::InputFormat::parse("log").unwrap(),
                &mut bytes,
            )
            .unwrap();
        assert_eq!(bytes, source.as_bytes());
        assert!(json_value("[ordinary](link)").is_none());
        assert!(json_value("```json\n{}\n```\n\nOther prose").is_none());
        assert!(json_value("{invalid}").is_none());
        assert_eq!(json_value("```json\nfalse\n```"), Some(Value::Bool(false)));
    }

    #[test]
    fn format_documents_keep_the_value_and_project_prose_only_in_markdown() {
        let value = serde_json::json!({
            "status": "success",
            "report": "# Review\n\n**Readable** output.",
            "count": 3,
        });
        let json = json_document(&value).unwrap();
        assert!(json.contains("```json"), "{json}");
        assert!(json.contains("\"report\""), "{json}");
        let yaml = yaml_document(&value).unwrap();
        assert!(yaml.contains("```yaml+markdown"), "{yaml}");
        assert!(yaml.contains("count: 3"), "{yaml}");
        let markdown = markdown_document(&value, &["report"]).unwrap();
        assert!(markdown.contains("# report"), "{markdown}");
        assert!(markdown.contains("**Readable**"), "{markdown}");
        assert!(markdown.contains("**count:** 3"), "{markdown}");
        // Markdown never adds data: every key appears exactly once.
        for key in ["status", "report", "count"] {
            assert_eq!(markdown.matches(key).count(), 1, "{key} in {markdown}");
        }
        // A value with no named prose field still renders as
        // Markdown structure, not a YAML dump.
        let plain = markdown_document(&value, &[]).unwrap();
        assert!(plain.contains("**count:** 3"), "{plain}");
        assert!(!plain.contains("```yaml"), "{plain}");
        // Without a prose-field selection, a multi-line value stays
        // a literal list item, not a promoted heading.
        assert!(plain.contains("**report:** # Review"), "{plain}");
        // Arrays of objects become tables, nested objects headings.
        let nested = markdown_document(
            &serde_json::json!({
                "summary": {"components": [{"path": ".", "state": "current"}, {"path": "src", "state": "current"}]},
                "status": "success",
            }),
            &[],
        )
        .unwrap();
        assert!(nested.contains("## summary"), "{nested}");
        assert!(nested.contains("| path | state |"), "{nested}");
        assert!(nested.contains("| . | current |"), "{nested}");
        assert!(nested.contains("**status:** success"), "{nested}");
    }

    #[test]
    fn status_rows_use_short_headings_and_blockers_are_lists_not_json() {
        let value = serde_json::json!({
            "status": "success",
            "command": "status",
            "summary": {
                "components": [{
                    "path": "maerg",
                    "state": "stale",
                    "total": 414,
                    "completed": 372,
                    "ready_count": 37,
                    "in_progress": 0,
                    "stuck_count": 4,
                    "ask_count": 1,
                    "next": null,
                    "execution_blocker": {
                        "kind": "fence",
                        "label": "cannot use TODO queue after revalidation: task `x`"
                    },
                    "checkpoint": null
                }],
                "attention": [{
                    "component": "maerg",
                    "task": "blocked-task",
                    "state": "blocked",
                    "reason": "Rust quality verification failed.",
                    "next": "kvist status maerg blocked-task"
                }],
                "rationale": "One row for the component."
            }
        });
        let markdown = markdown_document(&value, &["rationale"]).unwrap();
        // Short headings, not the raw canonical field names.
        // `next` is null on the only row, so that column is dropped
        // too; the heading row is exactly the columns with data.
        assert!(
            markdown.contains(
                "| path | state | total | done | ready | active | stuck | ask | blocker |"
            ),
            "{markdown}"
        );
        assert!(!markdown.contains("ready_count"), "{markdown}");
        assert!(!markdown.contains("stuck_count"), "{markdown}");
        assert!(!markdown.contains("execution_blocker"), "{markdown}");
        assert!(
            markdown
                .contains("| maerg | stale | 414 | 372 | 37 | 0 | 4 | 1 | cannot use TODO queue"),
            "{markdown}"
        );
        // The blocker is a readable list after the table, not a
        // JSON blob inside a cell.
        assert!(!markdown.contains("{\"kind\""), "{markdown}");
        assert!(markdown.contains("**blocker**"), "{markdown}");
        assert!(markdown.contains("- **kind:** fence"), "{markdown}");
        assert!(
            markdown.contains("- **label:** cannot use TODO queue"),
            "{markdown}"
        );
        // A null checkpoint column carries no data and is omitted.
        assert!(!markdown.contains("| checkpoint"), "{markdown}");
        // The attention table drops its redundant component column
        // (every row names the same component), keeping task, state,
        // reason and the next command.
        assert!(
            markdown.contains("| task | state | next | reason |"),
            "{markdown}"
        );
        assert!(markdown.contains("| blocked-task | blocked | kvist status maerg blocked-task | Rust quality verification failed. |"), "{markdown}");
    }

    #[test]
    fn uniform_component_column_is_dropped_and_empty_columns_are_omitted() {
        // A scoped status for one component: every attention row
        // names the same component, so the column is redundant.
        // A column that is empty on every row is omitted entirely.
        let value = serde_json::json!({
            "summary": {
                "components": [{
                    "path": "maerg",
                    "state": "stale",
                    "total": 2,
                    "completed": 1,
                    "ready_count": 1,
                    "in_progress": 0,
                    "stuck_count": 1,
                    "ask_count": 0,
                    "next": null,
                    "execution_blocker": null,
                    "checkpoint": null,
                    "tasks": [
                        {"task": "a", "state": "pending", "reason": ""},
                        {"task": "b", "state": "blocked", "reason": "nope"}
                    ]
                }],
                "attention": []
            }
        });
        let markdown = markdown_document(&value, &[]).unwrap();
        assert!(!markdown.contains("| checkpoint"), "{markdown}");
        // `tasks` rows keep all three columns: `reason` is present
        // on one row, so the column stays (empty cells render `-`).
        assert!(markdown.contains("| task | state | reason |"), "{markdown}");
        assert!(markdown.contains("| a | pending | - |"), "{markdown}");
        assert!(markdown.contains("| b | blocked | nope |"), "{markdown}");
    }

    #[test]
    fn table_cells_are_short_and_long_text_lives_below_the_table() {
        let long = "The verification failed because the fixture expects a different \
            registration path than the host suite uses, and the agent rewrote the manifest \
            instead of resuming through the flat tests projection.";
        let value = serde_json::json!({
            "summary": {
                "attention": [{
                    "task": "t1",
                    "state": "blocked",
                    "reason": long,
                    "next": "kvist status maerg t1"
                }]
            }
        });
        let markdown = markdown_document(&value, &[]).unwrap();
        // The cell is truncated, never the whole block of text.
        let table_row = markdown
            .lines()
            .find(|line| line.starts_with("| t1 |"))
            .expect("table row");
        assert!(table_row.ends_with("… |"), "{table_row}");
        assert!(table_row.chars().count() < 130, "{table_row}");
        assert!(!table_row.contains("flat tests projection"), "{table_row}");
        // The full text appears exactly once, as prose below the table.
        assert_eq!(markdown.matches(long).count(), 1, "{markdown}");
        assert!(markdown.contains("**reason — t1**"), "{markdown}");
        assert!(markdown.contains("**Details**"), "{markdown}");
        assert!(markdown.find("**Details**").unwrap() > markdown.find(table_row).unwrap());
    }

    #[test]
    fn multi_line_cell_flattens_and_keeps_its_full_text_below() {
        let value = serde_json::json!({
            "rows": [{
                "task": "t2",
                "state": "blocked",
                "reason": "First line of the diagnostic.\nSecond line with the actual cause."
            }]
        });
        let markdown = markdown_document(&value, &[]).unwrap();
        let table_row = markdown
            .lines()
            .find(|line| line.starts_with("| t2 |"))
            .expect("table row");
        assert!(!table_row.contains('\n'), "{table_row}");
        assert!(
            table_row.contains("First line of the diagnostic. Second line"),
            "{table_row}"
        );
        assert!(
            markdown.contains("First line of the diagnostic.\nSecond line"),
            "{markdown}"
        );
    }

    #[test]
    fn scalar_fields_group_into_one_tight_list_block() {
        let value = serde_json::json!({
            "status": "success",
            "command": "tasks",
            "result": {
                "component": ".",
                "total": 0,
                "ready_only": true,
                "next_ready": null
            }
        });
        let markdown = markdown_document(&value, &[]).unwrap();
        // Consecutive scalar fields are adjacent list items, not
        // blocks separated by blank lines.
        // serde_json maps iterate alphabetically: component,
        // next_ready, ready_only, total.
        assert!(
            markdown.contains(
                "- **component:** .\n- **next_ready:** -\n- **ready_only:** true\n- **total:** 0"
            ),
            "{markdown}"
        );
        assert!(markdown.contains("- **command:** tasks"), "{markdown}");
        // The heading still separates the group from what precedes it,
        // and the top-level scalar run is broken by the structured
        // `result` field: command and status are separate items.
        assert!(
            markdown.contains("## result\n\n\n- **component:** ."),
            "{markdown}"
        );
        assert!(
            markdown.contains("- **total:** 0\n\n\n- **status:** success"),
            "{markdown}"
        );
    }

    #[test]
    fn render_value_dispatches_all_three_formats_through_blad() {
        let value = serde_json::json!({
            "status": "success",
            "report": "# Review\n\n**Readable** output.",
            "count": 3,
        });
        let renderer = MarkdownRenderer::with_options(RenderOptions {
            yaml_markdown_fields: vec!["report".into()],
            ..RenderOptions::plain()
        });
        for (format, needle) in [
            ("json", "\"count\":3"),
            ("yaml", "count: 3"),
            ("markdown", "Review"),
            ("md", "Review"),
        ] {
            let mut bytes = Vec::new();
            renderer.render_value(&value, format, &mut bytes).unwrap();
            let text = String::from_utf8(bytes).unwrap();
            assert!(text.contains(needle), "{format}: {text}");
            assert!(!text.contains('\x1b'), "{format}: {text}");
        }
        let mut bytes = Vec::new();
        assert!(
            renderer
                .render_value(&value, "overview", &mut bytes)
                .is_err()
        );
    }

    #[test]
    fn concatenated_fences_do_not_merge_delimiters() {
        // Two fences concatenated without a separating blank line must keep
        // their delimiters distinct: the first closing delimiter and the
        // second opening delimiter are separate lines, so fence pairing
        // survives and a following document still parses as YAML.
        let pair = format!(
            "{}{}",
            yaml_document(&serde_json::json!({"report": "# Agent report"})).unwrap(),
            yaml_document(&serde_json::json!({"message": "Accepted default"})).unwrap()
        );
        assert!(
            pair.contains("```\n```yaml+markdown\n"),
            "closing and opening delimiters stay on separate lines: {pair:?}"
        );
        assert!(
            !pair.contains("``````"),
            "delimiters must not merge: {pair:?}"
        );
        let renderer = MarkdownRenderer::with_options(RenderOptions::plain());
        let mut bytes = Vec::new();
        renderer.render_markdown(&pair, &mut bytes).unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.contains("Agent report"), "{text}");
        assert!(text.contains("Accepted default"), "{text}");
    }

    #[test]
    fn narrow_markdown_log_fences_keep_the_entire_diagnostic_visible() {
        let mut renderer = MarkdownRenderer::with_options(RenderOptions::plain());
        renderer.set_width(Some(24));
        let mut bytes = Vec::new();
        renderer
            .render_markdown(
                &fenced("ERROR **command** failed with a permission fixture", "log"),
                &mut bytes,
            )
            .unwrap();
        let text = String::from_utf8(bytes).unwrap();
        assert!(text.lines().all(|line| line.len() <= 24), "{text}");
        assert_eq!(
            text.split_whitespace().collect::<Vec<_>>(),
            [
                "ERROR",
                "**command**",
                "failed",
                "with",
                "a",
                "permission",
                "fixture"
            ],
        );
    }
}
