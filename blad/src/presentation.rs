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
                    document.push_str("\n\n");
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
            for (field, field_value) in object {
                if fields.contains(&field.as_str()) && field_value.is_string() {
                    continue;
                }
                render_markdown_field(field, field_value, depth, fields, document)?;
            }
        }
        Value::Array(items) => {
            if items.iter().all(|item| item.is_object()) && !items.is_empty() {
                if !document.is_empty() {
                    document.push_str("\n\n");
                }
                let columns: Vec<String> = items
                    .iter()
                    .flat_map(|item| {
                        item.as_object()
                            .into_iter()
                            .flat_map(|object| object.keys().cloned())
                    })
                    .collect::<Vec<_>>();
                let mut seen = Vec::new();
                for column in columns {
                    if !seen.contains(&column) {
                        seen.push(column);
                    }
                }
                document.push_str(&format!(
                    "| {} |\n|{}|\n",
                    seen.join(" | "),
                    seen.iter().map(|_| "---").collect::<Vec<_>>().join("|")
                ));
                for item in items {
                    let object = item.as_object().unwrap();
                    let cells: Vec<String> = seen
                        .iter()
                        .map(|column| {
                            object
                                .get(column)
                                .map(scalar_markdown)
                                .unwrap_or_else(|| "-".to_owned())
                        })
                        .collect();
                    document.push_str(&format!("| {} |\n", cells.join(" | ")));
                }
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
                document.push_str(&format!("- **{key}:** {}", scalar_markdown(value)));
            } else {
                if !document.is_empty() {
                    document.push_str("\n\n");
                }
                document.push_str(&scalar_markdown(value));
            }
        }
    }
    Ok(())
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
            document.push_str(&format!("- **{field}:** {}", scalar_markdown(value)));
            Ok(())
        }
    }
}

/// A scalar as Markdown text: strings verbatim (single-line values
/// stay literal), `null` as `-`, everything else as its JSON
/// spelling.
fn scalar_markdown(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Null => "-".to_owned(),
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
