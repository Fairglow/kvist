use std::io::{self, Write};

use serde_yaml::Value;

use crate::{MarkdownRenderer, RenderCancellation};

pub(crate) fn render(
    renderer: &MarkdownRenderer,
    source: &str,
    output: &mut dyn Write,
    width: Option<usize>,
    cancellation: Option<&RenderCancellation>,
) -> io::Result<bool> {
    let invalid = |error| io::Error::new(io::ErrorKind::InvalidData, error);
    let mut value: Value = serde_yaml::from_str(source).map_err(invalid)?;
    let canonical = serde_yaml::to_string(&value).map_err(invalid)?;
    let namespaces: std::collections::BTreeSet<usize> = canonical
        .split("BLAD_YAML_PROSE_")
        .skip(1)
        .filter_map(|suffix| suffix.split_once('_')?.0.parse().ok())
        .collect();
    let namespace = (0..=namespaces.len())
        .find(|index| !namespaces.contains(index))
        .ok_or_else(|| io::Error::other("could not reserve a YAML prose marker"))?;
    let marker = format!("BLAD_YAML_PROSE_{namespace}_");
    let mut prose = Vec::new();
    replace_fields(
        &mut value,
        &renderer.options().yaml_markdown_fields,
        &marker,
        &mut prose,
    );
    if prose.is_empty() {
        return Ok(false);
    }

    let yaml = serde_yaml::to_string(&value).map_err(invalid)?;
    let syntax = crate::InputFormat::parse("yaml")
        .map_err(io::Error::other)?
        .resolved;
    let mut literal = renderer.clone();
    let mut options = literal.options().clone();
    options.yaml_markdown_fields.clear();
    literal.set_options(options);
    let mut chunk = String::new();
    let mut output = output;
    let mut rendered = 0;
    for line in yaml.lines() {
        if let Some(control) = cancellation {
            control.checkpoint()?;
        }
        let Some((prefix, text)) = line.rsplit_once(&marker).and_then(|(prefix, suffix)| {
            let index: usize = suffix.parse().ok()?;
            Some((prefix, prose.get(index)?))
        }) else {
            chunk.push_str(line);
            chunk.push('\n');
            continue;
        };
        let indent = block_indent(prefix);
        chunk.push_str(prefix);
        chunk.push_str("|-\n");
        literal.render_document(&chunk, syntax, &mut output)?;
        chunk.clear();

        let mut scalar = literal.clone();
        scalar.set_width(width.map(|width| width.saturating_sub(indent).max(1)));
        let mut bytes = Vec::new();
        scalar.render_controlled(text, &mut bytes, cancellation)?;
        let text = std::str::from_utf8(&bytes)
            .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
        for line in text.trim_end_matches('\n').lines() {
            writeln!(output, "{:indent$}{line}", "")?;
        }
        rendered += 1;
    }
    if rendered != prose.len() {
        return Err(io::Error::other("could not locate all YAML prose fields"));
    }
    literal.render_document(&chunk, syntax, &mut output)?;
    Ok(true)
}

fn block_indent(prefix: &str) -> usize {
    let head = prefix.trim_start();
    let mut indent = prefix.len() - head.len() + 2;
    let mut head = head;
    while let Some(rest) = head.strip_prefix("- ").filter(|rest| !rest.is_empty()) {
        indent += 2;
        head = rest;
    }
    indent
}

fn replace_fields(value: &mut Value, fields: &[String], marker: &str, prose: &mut Vec<String>) {
    match value {
        Value::Mapping(map) => {
            for (key, value) in map {
                if key
                    .as_str()
                    .is_some_and(|key| fields.iter().any(|f| f == key))
                {
                    if let Value::Sequence(items) = value {
                        for item in items {
                            replace_string(item, marker, prose);
                        }
                    } else {
                        replace_string(value, marker, prose);
                    }
                }
                replace_fields(value, fields, marker, prose);
            }
        }
        Value::Sequence(items) => {
            for item in items {
                replace_fields(item, fields, marker, prose);
            }
        }
        _ => {}
    }
}

fn replace_string(value: &mut Value, marker: &str, prose: &mut Vec<String>) {
    if let Value::String(text) = value
        && !text.trim().is_empty()
    {
        prose.push(std::mem::replace(text, format!("{marker}{}", prose.len())));
    }
}
