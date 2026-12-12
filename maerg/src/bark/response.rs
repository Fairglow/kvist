use std::io::{self, IsTerminal, Write};

use serde_json::Value;

use crate::presentation;

pub(super) const MAX_BYTES: usize = 16 * 1024 * 1024;
pub(crate) const SHELL_RESPONSE: &str = "KVIST_BARK_RESPONSE";

pub(super) fn markdown_fields() -> Vec<String> {
    [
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
    ]
    .map(str::to_owned)
    .into()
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
    let yaml = serde_yaml::to_string(&value).map_err(io::Error::other)?;
    Ok(format!(
        "\n\n{}\n\n",
        presentation::fence(&yaml, "yaml+markdown")
    ))
}

pub(super) fn display(value: Value, host: super::Theme) -> io::Result<()> {
    let source = document(value, &[])?;
    let options = if std::io::stdout().is_terminal() && host.is_enabled() {
        blad::RenderOptions::default()
    } else {
        blad::RenderOptions::plain()
    };
    let mut renderer = blad::MarkdownRenderer::with_options(blad::RenderOptions {
        yaml_markdown_fields: markdown_fields(),
        ..options
    });
    renderer.set_width(super::style::terminal_size().map(|(width, _)| width));
    let mut stdout = io::stdout().lock();
    renderer.render_markdown(&source, &mut stdout)?;
    stdout.flush()
}

pub(super) fn too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "one command response exceeds the 16-MiB presentation limit; inspect the retained task log",
    )
}
