//! The single output-format rule for every Kvist command.
//!
//! Every command builds one structured value — its canonical data — and
//! renders that value in exactly one of three formats:
//!
//! * **JSON** (default): the value as one compact, single-line JSON
//!   object — no pretty-printing, no indentation. This is the machine
//!   format and the source of truth for the data. Because every
//!   response occupies exactly one line, JSON output is NDJSON-shaped:
//!   one object per line, suitable for appendable streams, journals,
//!   and line-oriented consumers. The single trailing newline added by
//!   the process boundary is the only line break.
//! * **YAML** (`--format yaml`): a *lossless*, indented conversion of
//!   the same JSON value. Same fields, same values, same order of
//!   meaning; only the encoding differs. YAML is the readable form of
//!   the exact same structure: it stays machine-parseable, unlike
//!   Markdown, and a YAML consumer can read exactly what a JSON
//!   consumer reads. Choose YAML to inspect the structure by eye;
//!   choose JSON to parse it.
//! * **Markdown** (`--format markdown`, alias `md`): a human rendering of
//!   the *same* value, built by a command-specific Markdown renderer.
//!   Structure and presentation may differ — tables, Mermaid diagrams,
//!   headings, and prose — but the information must not. Markdown is
//!   for human digestion and real readability, at the cost of
//!   parseability: it is a presentation, not an encoding, and it is
//!   not meant to be parsed back into data. A Markdown rendering never
//!   adds data the JSON does not carry and never drops data the JSON
//!   carries, except where the renderer deliberately summarizes a
//!   collection (counts) and points at the drill-down command that
//!   exposes the full rows. Markdown is never a different dataset.
//!
//! There is no `overview` format and no `text` format: "overview" is a
//! *level of detail* (the default scope of a command), not an encoding.
//! Levels of detail are selected by scope and flags (`--details`,
//! `--verbose`, component/task positionals), never by `--format`.
//!
//! Precedence for choosing the format, highest first:
//!
//! 1. An explicit `--format` flag on the command line.
//! 2. The `KVIST_FORMAT` environment variable.
//! 3. `[output].format` in `kvist.toml`.
//! 4. The built-in default, `json`.
//!
//! An invalid value at any level is a hard error, never a silent
//! fallback: a misspelled format must fail loudly instead of printing
//! in a format the caller did not ask for.
//!
//! Presenters that render Markdown for humans (Bark, Krona) do not
//! choose a format; they receive the structured value and render it
//! themselves. Krona always renders Markdown — it never surfaces raw
//! JSON or YAML — so this module is also the place that tells Krona
//! which formats exist and how they relate.
//!
//! Bark is the exception that proves the rule: it *does* choose a
//! format, because the operator asked for one. Bark's children
//! always emit the canonical JSON value; the host then renders it
//! through Blad in the operator's stored `[output]` preference
//! (YAML by default for Bark, unlike the CLI's JSON default),
//! honouring an explicit `--format` or `KVIST_FORMAT` per command.
//! The YAML multi-line Markdown projection is a separate stored
//! preference (`[output].yaml_markdown_multiline`), on by default.

use std::fmt;

use clap::ValueEnum;
use serde::Serialize;

/// Environment variable that overrides the configured output format.
pub const ENV_VAR: &str = "KVIST_FORMAT";

/// The output encoding of a command response.
///
/// The variants are the *only* formats that exist. Parsing is strict:
/// `md` is an alias for `markdown`, and every other spelling is
/// rejected with a diagnostic that lists the accepted values.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, ValueEnum)]
#[clap(rename_all = "kebab-case")]
pub enum OutputFormat {
    /// Compact single-line JSON (NDJSON-shaped): the canonical data,
    /// the default. Never pretty-printed.
    #[default]
    Json,
    /// Lossless, indented YAML conversion of the same JSON value:
    /// readable structure, still machine-parseable.
    Yaml,
    /// Human rendering of the same value: Markdown tables and Mermaid.
    /// Readable for people, not parseable as data.
    #[clap(alias = "md")]
    Markdown,
}

impl OutputFormat {
    /// The stable spelling of the format, as accepted on the command
    /// line and in configuration.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Json => "json",
            Self::Yaml => "yaml",
            Self::Markdown => "markdown",
        }
    }

    /// Whether this format is a lossless encoding of the canonical
    /// value (JSON and YAML). Markdown is a rendering, not an encoding.
    pub const fn is_lossless(self) -> bool {
        matches!(self, Self::Json | Self::Yaml)
    }

    /// Parses a format name, accepting `md` as an alias for
    /// `markdown`. Case-insensitive; surrounding whitespace is
    /// trimmed. Returns the accepted spellings in the error so a
    /// typo is self-diagnosing.
    pub fn parse(value: &str) -> Result<Self, String> {
        match value.trim().to_ascii_lowercase().as_str() {
            "json" => Ok(Self::Json),
            "yaml" => Ok(Self::Yaml),
            "markdown" | "md" => Ok(Self::Markdown),
            other => Err(format!(
                "unknown output format `{other}`; expected one of: json, yaml, markdown (alias: md)"
            )),
        }
    }

    /// Resolves the effective format for a command from its sources,
    /// highest precedence first: explicit flag, `KVIST_FORMAT`,
    /// configured `[output].format`, then the `json` default.
    ///
    /// `explicit` is the `--format` flag value when the caller gave
    /// one. `configured` is the already-validated `[output].format`
    /// from `kvist.toml` (absent when the project has no such
    /// section). Invalid environment values are an error, not a
    /// fallback.
    pub fn resolve(
        explicit: Option<Self>,
        configured: Option<Self>,
    ) -> Result<Self, String> {
        if let Some(format) = explicit {
            return Ok(format);
        }
        if let Ok(raw) = std::env::var(ENV_VAR) {
            return Self::parse(&raw).map_err(|error| format!("{ENV_VAR}: {error}"));
        }
        Ok(configured.unwrap_or_default())
    }
}

impl fmt::Display for OutputFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl<'de> serde::Deserialize<'de> for OutputFormat {
    /// Deserializes from a string, accepting `md` as an alias for
    /// `markdown` (the clap `ValueEnum` alias does not apply to
    /// serde). Unknown spellings are an error, never a fallback.
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let raw = String::deserialize(deserializer)?;
        Self::parse(&raw).map_err(serde::de::Error::custom)
    }
}

/// Renders a canonical JSON value in a lossless format.
///
/// `Json` is compact: exactly one line, no indentation, no
/// pretty-printing — the NDJSON shape. `Yaml` is the same value
/// serialized as indented YAML, with key order preserved exactly as
/// the value carries it: readable structure that remains
/// machine-parseable, unlike Markdown. This function is the *only*
/// path by which a JSON value becomes YAML, so the two encodings can
/// never drift.
///
/// # Errors
///
/// Returns an error if the value cannot be serialized in the
/// requested format (in practice only a YAML serialization failure).
pub fn render_lossless(value: &serde_json::Value, format: OutputFormat) -> Result<String, String> {
    match format {
        OutputFormat::Json => Ok(serde_json::to_string(value).map_err(|error| {
            format!("cannot render JSON output: {error}")
        })?),
        OutputFormat::Yaml => serde_yaml::to_string(value).map_err(|error| {
            format!("cannot render YAML output: {error}")
        }),
        OutputFormat::Markdown => Err(
            "Markdown is a rendering, not a lossless encoding; use a command's Markdown renderer"
                .to_owned(),
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_spellings_and_rejects_unknown() {
        assert_eq!(OutputFormat::parse("json").unwrap(), OutputFormat::Json);
        assert_eq!(OutputFormat::parse("YAML").unwrap(), OutputFormat::Yaml);
        assert_eq!(
            OutputFormat::parse("markdown").unwrap(),
            OutputFormat::Markdown
        );
        assert_eq!(OutputFormat::parse("md").unwrap(), OutputFormat::Markdown);
        assert_eq!(OutputFormat::parse(" MD ").unwrap(), OutputFormat::Markdown);
        for bad in ["overview", "text", "", "jsonn", "mermaid", "yml"] {
            assert!(OutputFormat::parse(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn lossless_rendering_preserves_every_field() {
        let value = serde_json::json!({
            "status": "success",
            "count": 3,
            "items": ["a", "b", "c"],
            "nested": {"flag": true, "note": "line one\nline two"},
            "nothing": null,
        });
        let json = render_lossless(&value, OutputFormat::Json).unwrap();
        // JSON is compact and NDJSON-shaped: exactly one line, no
        // indentation, no pretty-printing.
        assert!(!json.contains('\n'), "JSON must be one line: {json:?}");
        assert!(!json.contains("  "), "JSON must not be indented: {json:?}");
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&json).unwrap(),
            value
        );
        let yaml = render_lossless(&value, OutputFormat::Yaml).unwrap();
        // YAML is indented and multi-line: the readable form of the
        // same structure, still machine-parseable.
        assert!(yaml.contains('\n'), "YAML must be multi-line");
        assert!(yaml.contains("  "), "YAML must be indented");
        let parsed: serde_yaml::Value = serde_yaml::from_str(&yaml).unwrap();
        let round_tripped: serde_json::Value =
            serde_json::to_value(parsed).unwrap();
        assert_eq!(round_tripped, value, "YAML must be lossless:\n{yaml}");
        assert!(render_lossless(&value, OutputFormat::Markdown).is_err());
    }

    #[test]
    fn default_is_json_and_lossless_formats_are_json_and_yaml() {
        assert_eq!(OutputFormat::default(), OutputFormat::Json);
        assert!(OutputFormat::Json.is_lossless());
        assert!(OutputFormat::Yaml.is_lossless());
        assert!(!OutputFormat::Markdown.is_lossless());
    }
}
