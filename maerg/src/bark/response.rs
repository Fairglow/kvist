use std::io::{self, Write};
use std::path::Path;

use serde_json::Value;

use crate::{output_format::OutputFormat, presentation};

/// The Bark output-format preference: which format responses are
/// rendered in, and whether multi-line string values are rendered
/// as Markdown when YAML is selected.
///
/// Bark defaults to YAML (unlike the CLI, which defaults to JSON):
/// an absent `[output].format` in `kvist.toml` is the YAML default
/// for Bark. `KVIST_FORMAT` and an explicit `--format` on the
/// command line override this preference for that command only;
/// neither writes it back. Changing the preference (menu or
/// `format` command) persists it to `[output]` in `kvist.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OutputPreference {
    pub format: crate::output_format::OutputFormat,
    pub yaml_markdown_multiline: bool,
}

impl Default for OutputPreference {
    fn default() -> Self {
        Self {
            format: crate::output_format::OutputFormat::Yaml,
            yaml_markdown_multiline: true,
        }
    }
}

impl OutputPreference {
    pub(crate) fn for_krona(explicit: Option<OutputFormat>) -> Self {
        Self {
            format: if explicit == Some(OutputFormat::Yaml) {
                OutputFormat::Yaml
            } else {
                OutputFormat::Json
            },
            yaml_markdown_multiline: false,
        }
    }

    /// The preference for a project, from `[output]` in its
    /// `kvist.toml` when present and readable. A missing or
    /// unreadable configuration yields the Bark default rather
    /// than masking the command's own configuration error.
    pub fn load(project: &Path) -> Self {
        crate::config::load(project)
            .map(|config| Self {
                format: config
                    .output
                    .format
                    .unwrap_or(crate::output_format::OutputFormat::Yaml),
                yaml_markdown_multiline: config.output.yaml_markdown_multiline,
            })
            .unwrap_or_default()
    }

    /// Resolves the format for one command: an explicit `--format`
    /// flag wins, then `KVIST_FORMAT`, then this preference.
    /// An invalid `KVIST_FORMAT` is an error, never a fallback.
    pub fn resolve(
        self,
        explicit: Option<crate::output_format::OutputFormat>,
    ) -> Result<Self, String> {
        let format = match explicit {
            Some(format) => format,
            None => match std::env::var(crate::output_format::ENV_VAR) {
                Ok(raw) => crate::output_format::OutputFormat::parse(&raw)
                    .map_err(|error| format!("{}: {error}", crate::output_format::ENV_VAR))?,
                Err(std::env::VarError::NotPresent) => self.format,
                Err(error) => return Err(format!("{}: {error}", crate::output_format::ENV_VAR)),
            },
        };
        Ok(Self {
            format,
            yaml_markdown_multiline: self.yaml_markdown_multiline,
        })
    }

    /// Renders a canonical value in this preference's format, as a
    /// transcript-ready Markdown document through Blad.
    pub fn document(self, value: &Value, redactions: &[String]) -> io::Result<String> {
        self.render_document(value, redactions, false)
    }

    pub(crate) fn structured_document(
        self,
        value: &Value,
        redactions: &[String],
    ) -> io::Result<String> {
        self.render_document(value, redactions, true)
    }

    fn render_document(
        self,
        value: &Value,
        redactions: &[String],
        literal_yaml: bool,
    ) -> io::Result<String> {
        let mut value = value.clone();
        if !redactions.is_empty() {
            redact_values(&mut value, redactions)?;
        }
        match self.format {
            crate::output_format::OutputFormat::Json => blad::presentation::json_document(&value),
            crate::output_format::OutputFormat::Yaml if literal_yaml => {
                let yaml = serde_yaml::to_string(&value).map_err(io::Error::other)?;
                Ok(blad::presentation::fenced(&yaml, "yaml"))
            }
            crate::output_format::OutputFormat::Yaml => blad::presentation::yaml_document(&value),
            crate::output_format::OutputFormat::Markdown => {
                blad::presentation::markdown_document(&value, MARKDOWN_FIELDS)
            }
        }
    }
}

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

/// Renders a canonical value to stdout through Blad, in the
/// selected format. The multi-line Markdown projection is a YAML
/// presentation detail: it is on by default (Bark has always
/// rendered multi-line prose as Markdown), and the preference's
/// toggle governs it. Single-line values stay literal in every
/// format.
pub(super) fn display(
    value: Value,
    host: super::Theme,
    preference: OutputPreference,
) -> io::Result<()> {
    let mut renderer = if host.is_enabled() {
        blad::presentation::stdout_renderer(MARKDOWN_FIELDS)
    } else {
        blad::MarkdownRenderer::with_options(blad::RenderOptions {
            yaml_markdown_fields: markdown_fields(),
            ..blad::RenderOptions::plain()
        })
    };
    let mut options = renderer.options().clone();
    options.yaml_markdown_multiline = preference.yaml_markdown_multiline;
    renderer.set_options(options);
    let mut stdout = io::stdout().lock();
    renderer.render_value(&value, preference.format.as_str(), &mut stdout)?;
    stdout.flush()
}

pub(super) fn too_large() -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        "one command response exceeds the 16-MiB presentation limit; inspect the retained task log",
    )
}
