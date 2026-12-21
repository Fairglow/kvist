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
