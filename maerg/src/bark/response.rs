use std::io::{self, Write};

use serde_json::Value;

use crate::presentation;

pub(super) const MAX_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const SHELL_RESPONSE: &str = "KVIST_BARK_RESPONSE";

pub(crate) const MARKDOWN_FIELDS: &[&str] = &[
    "message",
    "report",
    "markdown",
    "hint",
    "guidance",
    "reason",
    "description",
    "title",
    "summary",
    "rationale",
    "recommendation",
    "consequences",
    "question",
    "answer",
    "warnings",
    "error",
];

pub(crate) fn markdown_fields() -> Vec<String> {
    MARKDOWN_FIELDS
        .iter()
        .map(|&field| field.to_owned())
        .collect()
}

pub(super) fn parse(line: &[u8]) -> io::Result<Value> {
    let value: Value = serde_json::from_slice(line).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("invalid command JSON: {error}"),
        )
    })?;
    if !value.is_object() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a JSON object in command output",
        ));
    }
    Ok(value)
}

pub(super) fn document(mut value: Value, redactions: &[String]) -> io::Result<String> {
    fn redact_values(value: &mut Value, redactions: &[String]) -> io::Result<()> {
        match value {
            Value::String(text) => *text = presentation::redact(text, redactions),
            Value::Object(map) => {
                for (key, mut value) in std::mem::take(map) {
                    redact_values(&mut value, redactions)?;
                    if map
                        .insert(presentation::redact(&key, redactions), value)
                        .is_some()
                    {
                        return Err(io::Error::other(
                            "redaction made multiple response keys indistinguishable",
                        ));
                    }
                }
            }
            Value::Array(items) => {
                for item in items {
                    redact_values(item, redactions)?;
                }
            }
            _ => {}
        }
        Ok(())
    }
    if !redactions.is_empty() {
        redact_values(&mut value, redactions)?;
    }
    // No padding: the YAML document is already terminated, and the
    // surrounding transcript supplies its own spacing. (Padding here used
    // to leave two blank lines around every shell response.)
    blad::presentation::yaml_document(&value)
}

pub(super) fn display(value: Value, host: super::Theme) -> io::Result<()> {
    // JSON is the only response format, so Bark renders every
    // multi-line string value as Markdown, not just the named
    // prose fields: a `text`, `report`, or `diff` is prose by
    // construction, and single-line values stay literal YAML.
    let mut renderer = if host.is_enabled() {
        blad::presentation::stdout_renderer(MARKDOWN_FIELDS)
    } else {
        blad::MarkdownRenderer::with_options(blad::RenderOptions {
            yaml_markdown_fields: markdown_fields(),
            ..blad::RenderOptions::plain()
        })
    };
    let mut options = renderer.options().clone();
    options.yaml_markdown_multiline = true;
    renderer.set_options(options);
    let mut stdout = io::stdout().lock();
    renderer.render_json(&value, &mut stdout)?;
    stdout.flush()
}

pub(super) fn too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "one command response exceeds the 16-MiB presentation limit; inspect the retained task log",
    )
}
