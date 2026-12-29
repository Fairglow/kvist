//! Output formats and the one rule that governs them.
//!
//! Every command builds one structured value — its canonical data —
//! and the binary always writes that value as one compact,
//! single-line JSON object (NDJSON-shaped): no pretty-printing, no
//! indentation. JSON is the only form the CLI ever emits. Rendering
//! is the caller's job: Bark (the Kvist shell) renders the canonical
//! JSON value through Blad in the operator's selected format, and
//! any other consumer may render it however it likes, from the same
//! data.
//!
//! The three formats Bark can select:
//!
//! * **JSON**: the canonical value, one compact line — the machine
//!   format and the source of truth for the data.
//! * **YAML**: a *lossless*, indented conversion of the same JSON
//!   value. Same fields, same values, same order of meaning; only
//!   the encoding differs. YAML is the readable form of the exact
//!   same structure: it stays machine-parseable, unlike Markdown,
//!   and a YAML consumer can read exactly what a JSON consumer
//!   reads.
//! * **Markdown**: a human rendering of the *same* value, built by
//!   Blad's generic projection. Structure and presentation may
//!   differ — tables, headings, lists — but the information must
//!   not. Markdown is for human digestion and real readability, at
//!   the cost of parseability: it is a presentation, not an
//!   encoding, and it is not meant to be parsed back into data.
//!
//! There is no `overview` format and no `text` format: "overview" is
//! a *level of detail* (the default scope of a command), not an
//! encoding. Levels of detail are selected by scope and flags
//! (`--details`, `--verbose`, component/task positionals), never by
//! `--format`.
//!
//! Bark resolves the format per command, highest precedence first:
//!
//! 1. An explicit `--format` flag on the typed line.
//! 2. The `KVIST_FORMAT` environment variable.
//! 3. `[output].format` in `kvist.toml` (YAML by default in Bark,
//!    unlike the CLI's JSON-only output).
//! 4. The built-in YAML default for Bark.
//!
//! An invalid value at any level is a hard error, never a silent
//! fallback: a misspelled format must fail loudly instead of
//! printing in a format the caller did not ask for. `--json` is a
//! compatibility alias that selects the JSON form; the CLI already
//! emits it, so it changes nothing about the wire format.
//!
//! Presenters that render Markdown for humans (Bark, Krona) receive
//! the structured value and render it themselves. Krona always
//! renders Markdown — it never surfaces raw JSON or YAML — so this
//! module is also the place that tells Krona which formats exist
//! and how they relate.
//!
//! Bark is the host that *does* choose a format, because the
//! operator asked for one. Its children always emit the canonical
//! JSON value; the host then renders it through Blad in the
//! operator's stored `[output]` preference, honouring an explicit
//! `--format` or `KVIST_FORMAT` per command. The YAML multi-line
//! Markdown projection is a separate stored preference
//! (`[output].yaml_markdown_multiline`), on by default.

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
    fn stable_spellings_and_json_default() {
        assert_eq!(OutputFormat::Json.as_str(), "json");
        assert_eq!(OutputFormat::Yaml.as_str(), "yaml");
        assert_eq!(OutputFormat::Markdown.as_str(), "markdown");
        // The CLI's only emitted form is JSON; Bark's stored default
        // is YAML, which is why this default is the JSON one.
        assert_eq!(OutputFormat::default(), OutputFormat::Json);
    }
}
