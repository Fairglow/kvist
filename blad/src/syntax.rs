//! Syntect syntax selection with the full detection precedence.
//!
//! Shared syntect assets and the language-alias resolution that fenced-code
//! tags already use are reused here so the explicit override and the
//! automatic selection draw from one place.

use std::{path::Path, sync::OnceLock};
use syntect::parsing::{SyntaxDefinition, SyntaxReference, SyntaxSet};

/// A trusted input-format selection for `blad --input-format FORMAT` and
/// library hosts that want to bypass detection (R-006).
///
/// The format resolves once, up front, from the same tag vocabulary as
/// `--syntax`: structural diff/log formats, `markdown`, `text` and every
/// bundled syntect grammar (by name, alias or extension). Rendering trusts
/// the resolved classification verbatim — no path, extension, shebang or
/// content detection runs. An unknown tag is rejected at parse time with an
/// actionable message, never guessed.
#[derive(Debug)]
pub struct InputFormat {
    pub(crate) resolved: DocumentSyntax<'static>,
}

impl InputFormat {
    /// Resolve one user-supplied format tag.
    ///
    /// `Err` carries an actionable message for a tag that names neither a
    /// structural format, Markdown, plain text nor a bundled grammar.
    pub fn parse(tag: &str) -> Result<Self, String> {
        let tag = tag.trim();
        if let Some(language) = structured_language(tag) {
            return Ok(Self {
                resolved: DocumentSyntax::Structured(language),
            });
        }
        let resolved = match tag.to_ascii_lowercase().as_str() {
            "md" | "markdown" | "mdown" | "mkd" | "mkdn" => Some(DocumentSyntax::Markdown),
            "text" | "txt" | "plain" | "plaintext" | "plain text" => Some(DocumentSyntax::Plain),
            _ => find_by_tag(syntax_set(), tag).map(|syntax| match syntax.name.as_str() {
                "Markdown" => DocumentSyntax::Markdown,
                "Plain Text" => DocumentSyntax::Plain,
                _ => DocumentSyntax::Code(syntax),
            }),
        };
        resolved.map(|resolved| Self { resolved }).ok_or_else(|| {
            format!(
                "unknown input format '{}': expected markdown, plain, diff, log or a bundled syntax name",
                tag.escape_debug()
            )
        })
    }
}

pub(crate) fn syntax_set() -> &'static SyntaxSet {
    static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
    SYNTAXES.get_or_init(|| {
        let defaults = SyntaxSet::load_defaults_newlines();
        if defaults.find_syntax_by_name("TOML").is_some() {
            return defaults;
        }
        let mut builder = defaults.into_builder();
        let toml = SyntaxDefinition::load_from_str(include_str!("toml.sublime-syntax"), true, None)
            .expect("invalid embedded TOML syntax");
        builder.add(toml);
        builder.build()
    })
}

/// Resolve the syntax for a supplied explicit tag, a file path, and the
/// document's source text.
/// document's source text.
///
/// Precedence (CONTRACT.md "Document highlighting"): an explicitly supplied
/// syntax tag wins over the file extension, which wins over the source's
/// shebang line. An unrecognized override is unstyled instead of silently
/// selecting a different language.
pub(crate) fn select_syntax<'a>(
    ss: &'a SyntaxSet,
    explicit_tag: &str,
    path: &str,
    source: &str,
) -> Option<&'a SyntaxReference> {
    let explicit = (!explicit_tag.trim().is_empty()).then_some(explicit_tag);
    match DocumentSyntax::detect(ss, explicit, Some(Path::new(path)), source) {
        DocumentSyntax::Code(syntax) => Some(syntax),
        DocumentSyntax::Markdown => ss.find_syntax_by_name("Markdown"),
        DocumentSyntax::Plain => ss.find_syntax_by_name("Plain Text"),
        DocumentSyntax::Structured(_) => None,
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum DocumentSyntax<'a> {
    Markdown,
    Code(&'a SyntaxReference),
    Structured(&'static str),
    Plain,
}

impl<'a> DocumentSyntax<'a> {
    pub fn detect(
        ss: &'a SyntaxSet,
        explicit: Option<&str>,
        path: Option<&Path>,
        source: &str,
    ) -> Self {
        let extension = path.and_then(Path::extension).and_then(|s| s.to_str());
        for (is_override, tag) in [(true, explicit), (false, extension)] {
            let Some(tag) = tag.map(str::trim) else {
                continue;
            };
            if let Some(language) = structured_language(tag) {
                return Self::Structured(language);
            }
            // Every tag, explicit or not, is resolved through the bundled
            // syntect grammar set by name and extension (R-002). There is no
            // hand-maintained allowlist: a grammar that ships with syntect is
            // selectable through the same lookup as an explicit `--syntax`.
            let syntax = match tag.to_ascii_lowercase().as_str() {
                "md" | "markdown" | "mdown" | "mkd" | "mkdn" => Some(Self::Markdown),
                "text" | "txt" | "plain" | "plaintext" | "plain text" => Some(Self::Plain),
                _ => find_by_tag(ss, tag).map(|syntax| match syntax.name.as_str() {
                    "Markdown" => Self::Markdown,
                    "Plain Text" => Self::Plain,
                    _ => Self::Code(syntax),
                }),
            };
            if let Some(syntax) = syntax {
                return match syntax {
                    Self::Plain if !is_override => Self::plain_or_frontmatter(source),
                    _ => syntax,
                };
            }
            // Only the explicit override ends the search. An unmatched file
            // extension is not a statement about the document's language, so
            // an extensionless shebang script, a diff stream and a log stream
            // still resolve through the content checks below (R-002, R-003,
            // R-004). An unresolvable explicit tag stays plain instead of
            // silently selecting a different language.
            if is_override {
                return Self::Plain;
            }
        }
        if let Some(syntax) = shebang_syntax(ss, source) {
            return Self::Code(syntax);
        }
        let mut lines = source.lines();
        if let Some(first) = lines.next() {
            if first.starts_with("diff --git ")
                || (first.starts_with("--- ")
                    && lines.next().is_some_and(|line| line.starts_with("+++ ")))
            {
                return Self::Structured(DIFF);
            }
            // A diff embedded in tool output often follows a short header
            // (for example "Edited src/main.rs:"). Scan a bounded prefix
            // for a diff header so the whole stream renders line by line
            // with correct removed/added colouring instead of falling
            // through to Markdown, which joins the lines into one prose
            // paragraph and paints added lines with the removed colour.
            let mut previous = first;
            for line in lines.by_ref().take(8) {
                if line.starts_with("diff --git ")
                    || (previous.starts_with("--- ") && line.starts_with("+++ "))
                {
                    return Self::Structured(DIFF);
                }
                previous = line;
            }
            let mut words = first.split_whitespace();
            if words.next().is_some_and(is_timestamp)
                && words.next().and_then(LogSeverity::classify).is_some()
            {
                return Self::Structured(LOG);
            }
            if extension.is_none() && first.starts_with("# ") {
                return Self::Markdown;
            }
        }
        if path.is_none() {
            // Existing stdin users may stream Markdown without a filename.
            Self::Markdown
        } else {
            Self::plain_or_frontmatter(source)
        }
    }

    fn plain_or_frontmatter(source: &str) -> Self {
        if crate::frontmatter::prefix(source).is_some() {
            Self::Markdown
        } else {
            Self::Plain
        }
    }
}

/// Resolve a source's leading shebang line to a syntax, without any fallback.
///
/// Only the first line is considered, and only a `#!`-prefixed line that
/// names a recognized interpreter resolves.
pub(crate) fn shebang_syntax<'a>(ss: &'a SyntaxSet, source: &str) -> Option<&'a SyntaxReference> {
    let first = source.lines().next()?;
    let shebang = first.strip_prefix("#!")?;
    // `env` is a shim: the interpreter it actually runs is the following
    // token, so `#!/usr/bin/env python3` must classify as Python.
    let mut tokens = shebang.split_whitespace();
    let raw = tokens.next()?;
    let interpreter = raw.rsplit('/').next().unwrap_or(raw);
    let interpreter = if interpreter == "env" {
        let target = tokens.next()?;
        target.rsplit('/').next().unwrap_or(target)
    } else {
        interpreter
    };
    let name = match interpreter {
        "node" => "JavaScript",
        _ if interpreter.starts_with("python") => "Python",
        _ if interpreter.starts_with("perl") => "Perl",
        _ if interpreter == "ruby" => "Ruby",
        _ if interpreter.starts_with("lua") => "Lua",
        _ => {
            return find_by_tag(ss, interpreter)
                .or_else(|| ss.find_syntax_by_first_line(first))
                .filter(|syntax| syntax.name != "Plain Text");
        }
    };
    ss.find_syntax_by_name(name)
}

/// Resolve one supplied tag (an explicit syntax name, an alias, or a file
/// extension) to a syntax, without the plain-text fallback.
pub(crate) fn find_by_tag<'a>(ss: &'a SyntaxSet, tag: &str) -> Option<&'a SyntaxReference> {
    let tag = tag.trim();
    if tag.is_empty() {
        return None;
    }

    let aliases = [
        ("rs", "Rust"),
        ("rust", "Rust"),
        ("py", "Python"),
        ("python", "Python"),
        ("js", "JavaScript"),
        ("javascript", "JavaScript"),
        ("ts", "TypeScript"),
        ("typescript", "TypeScript"),
        ("sh", "Bash"),
        ("bash", "Bash"),
        ("zsh", "Bash"),
        ("hemlock", "Hemlock"),
    ];

    for (alias, name) in &aliases {
        if tag == *alias
            && let Some(s) = ss.find_syntax_by_name(name)
        {
            return Some(s);
        }
    }

    if let Some(s) = ss.find_syntax_by_name(tag) {
        return Some(s);
    }

    if let Some(s) = ss.find_syntax_by_extension(tag) {
        return Some(s);
    }

    ss.find_syntax_by_name(&tag.to_uppercase())
}

/// A unified-diff (or patch-stream) document.
pub(crate) const DIFF: &str = "diff";
/// A structured log document.
pub(crate) const LOG: &str = "log";

pub(crate) fn structured_language(tag: &str) -> Option<&'static str> {
    match tag.to_ascii_lowercase().as_str() {
        DIFF | "patch" | "u_diff" | "udiff" => Some(DIFF),
        LOG | "syslog" | "journal" => Some(LOG),
        _ => None,
    }
}

/// Which role a single line of a unified diff plays.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DiffKind {
    /// A patch header line introducing a change.
    Header,
    FileHeader,
    IndexHeader,
    /// A hunk coordinate line (`@@ … @@`).
    Hunk,
    /// A line removed from the source (`-`).
    Deletion,
    /// A line added to the source (`+`).
    Addition,
    /// An unchanged context line, including a same-line marker (`\`).
    Context,
}

impl DiffKind {
    /// Classify one line of a unified diff or patch stream.
    pub fn classify(line: &str) -> Self {
        if line.starts_with("@@") {
            Self::Hunk
        } else if line.starts_with("--- ") || line.starts_with("+++ ") {
            Self::FileHeader
        } else if line.starts_with("index ") {
            Self::IndexHeader
        } else if line.starts_with("diff ")
            || line.starts_with("new file")
            || line.starts_with("deleted file")
            || line.starts_with("rename")
            || line.starts_with("similarity ")
            || line.starts_with("dissimilarity ")
            || line.starts_with("old mode")
            || line.starts_with("new mode")
            || line.starts_with("Binary files")
            || line.starts_with("GIT binary patch")
        {
            Self::Header
        } else if line.starts_with("+") {
            Self::Addition
        } else if line.starts_with("-") {
            Self::Deletion
        } else {
            Self::Context
        }
    }
}

/// Which severity a log line carries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LogSeverity {
    Debug,
    Info,
    Warn,
    Error,
}

impl LogSeverity {
    /// Classify a whole word (case-insensitive, surrounding punctuation
    /// ignored) into a severity, if it names one.
    pub fn classify(word: &str) -> Option<Self> {
        let word = word
            .trim()
            .trim_matches(|c: char| !c.is_ascii_alphanumeric())
            .to_ascii_lowercase();
        match word.as_str() {
            "debug" | "trace" | "verbose" | "dbg" | "vt" => Some(Self::Debug),
            "info" | "information" | "notice" | "i" => Some(Self::Info),
            "warning" | "warn" | "w" => Some(Self::Warn),
            "error" | "err" | "failure" | "fail" | "critical" | "crit" | "severe" | "fatal"
            | "emerg" | "emergency" | "alert" | "panic" | "e" => Some(Self::Error),
            _ => None,
        }
    }
}

/// Recognize a leading ISO date and time without normalizing its text.
fn is_timestamp(word: &str) -> bool {
    let bytes = word.trim().as_bytes();
    bytes.len() >= 19
        && [4, 7, 10, 13, 16]
            .into_iter()
            .zip(b"--T::")
            .all(|(i, b)| bytes[i] == *b)
        && bytes[..19]
            .iter()
            .enumerate()
            .all(|(i, b)| matches!(i, 4 | 7 | 10 | 13 | 16) || b.is_ascii_digit())
}

/// One styled run of a diff or log line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LineStyle {
    /// The role this run plays (a diff kind, a log severity, …).
    pub kind: LineStyleKind,
    /// The SGR parameter string that styles the run (no `ESC [` or `m`).
    pub sgr: &'static str,
}

/// The role a styled run plays in a highlighted line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum LineStyleKind {
    /// Unstyled text (plain routing is preserved for such runs).
    Plain,
    /// A patch header line.
    DiffHeader,
    DiffFileHeader,
    DiffIndexHeader,
    /// A hunk coordinate line.
    DiffHunk,
    /// A removed source line.
    DiffDeletion,
    /// An added source line.
    DiffAddition,
    /// An unchanged diff context line.
    DiffContext,
    /// A dimmed ISO/syslog timestamp.
    LogTimestamp,
    /// A log severity token.
    LogSeverity(LogSeverity),
    /// Ordinary log message text.
    LogMessage,
}

impl LineStyleKind {
    /// The SGR parameter string for this role, or none for plain text.
    pub fn style(self) -> Option<LineStyle> {
        match self {
            LineStyleKind::Plain => None,
            LineStyleKind::DiffHeader => Some(LineStyle {
                kind: self,
                sgr: "1;36",
            }),
            LineStyleKind::DiffFileHeader => Some(LineStyle {
                kind: self,
                sgr: "1;4;36",
            }),
            LineStyleKind::DiffIndexHeader => Some(LineStyle {
                kind: self,
                sgr: "2;36",
            }),
            LineStyleKind::DiffHunk => Some(LineStyle {
                kind: self,
                sgr: "36",
            }),
            LineStyleKind::DiffDeletion => Some(LineStyle {
                kind: self,
                sgr: "31",
            }),
            LineStyleKind::DiffAddition => Some(LineStyle {
                kind: self,
                sgr: "32",
            }),
            LineStyleKind::DiffContext => Some(LineStyle {
                kind: self,
                sgr: "2",
            }),
            LineStyleKind::LogTimestamp => Some(LineStyle {
                kind: self,
                sgr: "2",
            }),
            LineStyleKind::LogSeverity(severity) => {
                let sgr = match severity {
                    LogSeverity::Debug => "35",
                    LogSeverity::Info => "34",
                    LogSeverity::Warn => "33",
                    LogSeverity::Error => "1;31",
                };
                Some(LineStyle { kind: self, sgr })
            }
            LineStyleKind::LogMessage => None,
        }
    }
}

/// Highlight one line of a unified diff (R-003) or structured log (R-004)
/// into styled runs whose text, in order, exactly reproduces the source line.
///
/// Returns `None` when the language is not a diff or log — the shared
/// renderer then falls back to the ordinary syntect path, so plain and
/// Markdown routing are preserved.
pub(crate) fn highlight_structured_line<'a>(
    language: &str,
    line: &'a str,
) -> Option<Vec<(LineStyle, &'a str)>> {
    match structured_language(language.trim())? {
        DIFF => Some(vec![(DiffKind::classify(line).into(), line)]),
        LOG => {
            let mut words = line.split_whitespace();
            let first = words.next().unwrap_or_default();
            let mut spans = Vec::with_capacity(3);
            let mut offset = 0;
            let severity = if is_timestamp(first) {
                offset = line.len() - line.trim_start().len() + first.len();
                spans.push((LineStyleKind::LogTimestamp.into(), &line[..offset]));
                words.next().unwrap_or_default()
            } else {
                first
            };
            if let Some(severity_kind) = LogSeverity::classify(severity) {
                let start = line.len() - line[offset..].trim_start().len();
                if offset < start {
                    spans.push((LineStyleKind::LogMessage.into(), &line[offset..start]));
                }
                offset = start + severity.len();
                spans.push((
                    LineStyleKind::LogSeverity(severity_kind).into(),
                    &line[start..offset],
                ));
            }
            spans.push((LineStyleKind::LogMessage.into(), &line[offset..]));
            Some(spans)
        }
        _ => None,
    }
}

impl From<DiffKind> for LineStyle {
    fn from(kind: DiffKind) -> Self {
        let role = match kind {
            DiffKind::Header => LineStyleKind::DiffHeader,
            DiffKind::FileHeader => LineStyleKind::DiffFileHeader,
            DiffKind::IndexHeader => LineStyleKind::DiffIndexHeader,
            DiffKind::Hunk => LineStyleKind::DiffHunk,
            DiffKind::Deletion => LineStyleKind::DiffDeletion,
            DiffKind::Addition => LineStyleKind::DiffAddition,
            DiffKind::Context => LineStyleKind::DiffContext,
        };
        role.style().unwrap_or(LineStyle {
            kind: LineStyleKind::Plain,
            sgr: "",
        })
    }
}

impl From<LineStyleKind> for LineStyle {
    fn from(kind: LineStyleKind) -> Self {
        match kind.style() {
            Some(style) => style,
            None => LineStyle { kind, sgr: "" },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{MarkdownRenderer, RenderOptions, theme::ColorDepth};

    #[test]
    fn explicit_syntax_overrides_file_extension() {
        let ss = syntax_set();

        // No explicit selection: the `.rs` extension selects Rust.
        let automatic = select_syntax(ss, "", "sample.rs", "fn main() {}\n").unwrap();
        assert_eq!(automatic.name, "Rust");

        // The same path with an explicit Python selection stays Python.
        let explicit = select_syntax(ss, "python", "sample.rs", "fn main() {}\n").unwrap();
        assert_eq!(explicit.name, "Python");

        // The explicit selection must override the automatic one for the
        // same path, not merely both resolve.
        assert_ne!(
            explicit.name, automatic.name,
            "explicit Python selection must override the automatic Rust selection"
        );
    }

    /// The trusted `--input-format` selection (R-006): structural formats,
    /// Markdown, plain text and bundled grammars resolve through the shared
    /// tag vocabulary; an unknown tag is an explicit error, never a guess and
    /// never a silent fallback to detection.
    #[test]
    fn input_format_trusts_the_user_selection() {
        // Structural formats route to the dedicated renderers.
        for (tag, language) in [
            ("diff", DIFF),
            ("patch", DIFF),
            ("log", LOG),
            ("syslog", LOG),
        ] {
            let format = InputFormat::parse(tag).unwrap();
            assert!(
                matches!(format.resolved, DocumentSyntax::Structured(found) if found == language),
                "{tag} must route to {language}, got {:?}",
                format.resolved
            );
        }

        // Markdown and plain text resolve without detection.
        for tag in ["markdown", "md", "text", "plain", "txt"] {
            let format = InputFormat::parse(tag).unwrap();
            assert!(
                matches!(
                    format.resolved,
                    DocumentSyntax::Markdown | DocumentSyntax::Plain
                ),
                "{tag} must resolve a document route"
            );
        }
        assert!(matches!(
            InputFormat::parse("markdown").unwrap().resolved,
            DocumentSyntax::Markdown
        ));
        assert!(matches!(
            InputFormat::parse("text").unwrap().resolved,
            DocumentSyntax::Plain
        ));

        // Bundled grammars resolve by name, alias and extension, exactly like
        // `--syntax` and fenced-code tags.
        for (tag, name) in [
            ("json", "JSON"),
            ("yaml", "YAML"),
            ("toml", "TOML"),
            ("rust", "Rust"),
            ("py", "Python"),
            ("javascript", "JavaScript"),
            ("go", "Go"),
        ] {
            let format = InputFormat::parse(tag).unwrap();
            match format.resolved {
                DocumentSyntax::Code(syntax) => {
                    assert_eq!(syntax.name, name, "{tag} must select {name}")
                }
                other => panic!("{tag} must select a grammar, got {other:?}"),
            }
        }

        // An unknown format is reported, not guessed: no plain-text fallback
        // and no detection fallback.
        let error = InputFormat::parse("not-a-format").unwrap_err();
        assert!(error.contains("not-a-format"), "{error}");
        assert!(error.contains("expected"), "{error}");
    }

    #[test]
    fn unresolved_override_renders_as_plain_text() {
        let ss = syntax_set();

        let fallback = select_syntax(ss, "no-such-lang", "sample.rs", "fn main() {}\n").unwrap();
        assert_eq!(fallback.name, "Plain Text");

        // Neither the tag nor any path extension resolves: plain text.
        let plain = select_syntax(ss, "", "", "just some words\n").unwrap();
        assert_eq!(plain.name, "Plain Text");
    }

    #[test]
    fn source_selection_handles_shebang_and_plain_text() {
        let ss = syntax_set();

        // An extensionless Python script is classified by its shebang.
        let shebang =
            select_syntax(ss, "", "script", "#!/usr/bin/env python3\nprint('hi')\n").unwrap();
        assert_eq!(shebang.name, "Python");

        // An unrecognized file with no extension and no shebang stays plain
        // text — inert, not misclassified.
        let plain = select_syntax(ss, "", "notes.txt", "hello world\n").unwrap();
        assert_eq!(plain.name, "Plain Text");

        // An unrecognized extension with no shebang also stays plain text.
        let unknown = select_syntax(ss, "", "data.xyz", "opaque bytes\n").unwrap();
        assert_eq!(unknown.name, "Plain Text");

        // Auto-detection with no shebang: the `.rs` extension selects Rust.
        let rust = select_syntax(ss, "", "sample.rs", "fn main() {}\n").unwrap();
        assert_eq!(rust.name, "Rust");

        // The shebang must not win over a resolvable extension. Use different
        // languages for each so the assertion proves their order, not merely
        // that both resolve.
        let extension_wins =
            select_syntax(ss, "", "tool.rs", "#!/usr/bin/env python3\nprint('hi')\n").unwrap();
        assert_eq!(extension_wins.name, "Rust");
        // ...and not over an explicit tag either.
        let explicit_wins = select_syntax(
            ss,
            "python",
            "tool.rs",
            "#!/usr/bin/env python3\nprint('hi')\n",
        )
        .unwrap();
        assert_eq!(explicit_wins.name, "Python");

        // A shebang naming an unresolvable interpreter falls through to
        // plain text rather than guessing.
        let unresolvable =
            select_syntax(ss, "", "mystery", "#!/usr/bin/totally-unknown\nx\n").unwrap();
        assert_eq!(unresolvable.name, "Plain Text");
    }

    /// A recognized whole-file source or data document is highlighted in its
    /// selected language (R-002, R-003, R-006), while unsupported input stays
    /// inert. Selection is exercised exactly as the standalone dump, the
    /// interactive pager and `DocumentViewer` exercise it: one document, one
    /// shared selection, one syntect theme.
    #[test]
    fn whole_file_syntax_covers_source_and_data_formats() {
        let ss = syntax_set();

        // The named formats resolve through the bundled grammar set by
        // extension, using the same shared lookup that fenced-code tags and
        // `--syntax` use — not a hand-maintained allowlist. `.go`, `.c` and
        // `.cpp` are selected by the same call that selects `.toml`.
        const EXTENSIONS: &[(&str, &str)] = &[
            ("sample.json", "JSON"),
            ("sample.toml", "TOML"),
            ("sample.yaml", "YAML"),
            ("sample.yml", "YAML"),
            ("sample.rs", "Rust"),
            ("sample.go", "Go"),
            ("sample.c", "C"),
            ("sample.cpp", "C++"),
            ("sample.js", "JavaScript"),
        ];
        // Every whole-file source and data sample carries indentation, a blank
        // line, a comment, punctuation and Markdown-looking text. Highlighting
        // styles the tokens; it must never rewrite the document.
        let source = "# Title\n\nfn main() {\n    // a comment\n    let x = [1, 2, 3];\n}\n";
        let mut styles = Vec::new();
        for (path, language) in EXTENSIONS {
            let syntax = select_syntax(ss, "", path, source)
                .unwrap_or_else(|| panic!("{path} must resolve a syntax"));
            assert_eq!(syntax.name, *language, "{path} selected {}", syntax.name);
            assert_ne!(
                syntax.name, "Plain Text",
                "{path} must not fall back to plain text"
            );
            let styled = render_file(path, source);
            assert!(
                styled.contains("\x1b["),
                "{path} must be visibly styled: {styled:?}"
            );
            assert_eq!(
                strip_ansi(&styled),
                source,
                "{path} highlighting must preserve the source exactly"
            );
            styles.push(styled);
        }
        // The styles differ: the selection reaches the theme, not merely the
        // name lookup.
        assert!(
            styles.windows(2).any(|pair| pair[0] != pair[1]),
            "each language must render with its own styling"
        );

        // The bundled grammars stay reachable by name, not only by extension.
        for (tag, name) in [
            ("toml", "TOML"),
            ("go", "Go"),
            ("c", "C"),
            ("cpp", "C++"),
            ("javascript", "JavaScript"),
            ("yaml", "YAML"),
            ("json", "JSON"),
            ("rust", "Rust"),
        ] {
            let found = find_by_tag(ss, tag).unwrap_or_else(|| panic!("bundled grammar {tag}"));
            assert_eq!(found.name, name);
        }

        // Unified diffs and patches keep their dedicated renderer instead of
        // the generic syntect path (R-003), for a named file and for a stream.
        let patch = "diff --git a/f b/f\nindex 123..456 100644\n--- a/f\n+++ b/f\n@@ -1,2 +1,2 @@\n-old\n+new\n context\n";
        for path in ["changes.diff", "changes.patch"] {
            assert!(
                matches!(
                    DocumentSyntax::detect(ss, None, Some(Path::new(path)), patch),
                    DocumentSyntax::Structured(lang) if lang == DIFF
                ),
                "{path} must route to the diff renderer"
            );
        }
        let diff = render_file("changes.diff", patch);
        let style_at_marker = |needle| {
            let line = crate::terminal_text::TerminalLine::new(rendered_line(&diff, needle));
            let (_, sgr) = line.styled_cells().next().unwrap();
            crate::viewer::terminal_style(&sgr)
        };
        let context = style_at_marker(" context");
        let mut seen = vec![context];
        for marker in ["diff --git", "index ", "--- a/f", "@@", "-old", "+new"] {
            let style = style_at_marker(marker);
            assert!(
                style
                    .fg
                    .is_some_and(|fg| fg != ratatui::style::Color::Reset),
                "{marker:?} must have a foreground color"
            );
            assert!(!seen.contains(&style), "{marker:?} repeats style {style:?}");
            seen.push(style);
        }
        assert_eq!(style_at_marker("+++ b/f"), style_at_marker("--- a/f"));
        assert_eq!(strip_ansi(&diff), patch);

        // Multiline constructs stay one document: an unterminated block
        // comment and a block string are styled, and the text is unchanged.
        let multiline = "/* one\n   two */\nlet text = \"\"\"\nkept as-is\n\"\"\";\n";
        let styled = render_file("sample.rs", multiline);
        assert_eq!(strip_ansi(&styled), multiline);
        assert!(styled.contains("\x1b["), "multiline comment must be styled");

        // The explicit selection reaches the renderer, not only the selector:
        // `--syntax python` on a `.rs` file overrides the extension (R-006).
        let syntax = DocumentSyntax::detect(
            syntax_set(),
            Some("python"),
            Some(Path::new("sample.rs")),
            source,
        );
        let mut explicit = Vec::new();
        MarkdownRenderer::with_options(RenderOptions::default())
            .render_document(source, syntax, &mut explicit)
            .unwrap();
        let explicit = String::from_utf8(explicit).unwrap();
        assert_eq!(strip_ansi(&explicit), source);
        assert_ne!(
            explicit,
            render_file("sample.rs", source),
            "an explicit syntax must change the rendering, not only the name"
        );
        let inert = render_file("sample.xyz", "opaque bytes\n");
        assert!(!inert.contains("\x1b["), "unsupported input stays inert");

        // Color-off behavior is unchanged: the same document renders as its
        // literal source with no escape sequences.
        let mut plain = Vec::new();
        MarkdownRenderer::with_options(RenderOptions {
            color_depth: ColorDepth::None,
            ..RenderOptions::plain()
        })
        .render_document(
            source,
            DocumentSyntax::Code(ss.find_syntax_by_name("TOML").unwrap()),
            &mut plain,
        )
        .unwrap();
        let plain = String::from_utf8(plain).unwrap();
        assert_eq!(plain, source);
        assert!(!plain.contains("\x1b["));

        // Markdown rendering stays on Markdown routes only.
        assert!(matches!(
            DocumentSyntax::detect(ss, None, Some(Path::new("notes.md")), source),
            DocumentSyntax::Markdown
        ));
        assert!(matches!(
            DocumentSyntax::detect(ss, None, Some(Path::new("sample.json")), source),
            DocumentSyntax::Code(_)
        ));
    }

    /// The local offline TOML grammar resolves through every selection route
    /// (extension, explicit tag, and shared name lookup), styles visibly, and
    /// never rewrites the document.
    #[test]
    fn local_toml_grammar_selects_and_styles_without_rewriting() {
        let ss = syntax_set();

        let by_extension = select_syntax(ss, "", "config.toml", "").unwrap();
        assert_eq!(by_extension.name, "TOML");
        let explicit = select_syntax(ss, "toml", "config.ini", "").unwrap();
        assert_eq!(explicit.name, "TOML");

        // A real TOML document is visibly styled and preserved exactly:
        // indentation, blank lines, comments, punctuation and Markdown-looking
        // text all stay literal while tokens carry color.
        let toml = "\
# a comment
title = \"Blad\"

[package]
name = 'kvist-blad'
version = \"0.3.5\"
enabled = true
port = 8080
ratio = 1.5
hex = 0xFF
date = 2026-01-02T03:04:05Z
tags = [\"a\", \"b\"]
multi = \"\"\"
kept as-is
\"\"\"
";
        let styled = render_file("config.toml", toml);
        assert!(
            styled.contains("\x1b["),
            "TOML must be visibly styled: {styled:?}"
        );
        assert_eq!(
            strip_ansi(&styled),
            toml,
            "TOML highlighting must preserve the source exactly"
        );
        let interior = rendered_line(&styled, "kept as-is");
        let standalone = render_file("config.toml", "kept as-is\n");
        assert!(interior.contains("\x1b["), "{interior:?}");
        assert_ne!(
            interior,
            rendered_line(&standalone, "kept as-is"),
            "the same text must be styled differently inside a multiline string"
        );

        // Color-off behavior is unchanged: literal source, no escapes.
        let mut plain = Vec::new();
        MarkdownRenderer::with_options(RenderOptions {
            color_depth: ColorDepth::None,
            ..RenderOptions::plain()
        })
        .render_document(toml, DocumentSyntax::Code(by_extension), &mut plain)
        .unwrap();
        let plain = String::from_utf8(plain).unwrap();
        assert_eq!(plain, toml);
        assert!(!plain.contains("\x1b["));
    }

    /// Render one whole file exactly as the dump, pager and embedded viewer
    /// render it: one document in its selected language.
    fn render_file(path: &str, source: &str) -> String {
        let syntax = DocumentSyntax::detect(syntax_set(), None, Some(Path::new(path)), source);
        let mut output = Vec::new();
        MarkdownRenderer::with_options(RenderOptions::default())
            .render_document(source, syntax, &mut output)
            .unwrap();
        String::from_utf8(output).unwrap()
    }

    #[test]
    fn diff_and_log_detection_routes_streams_to_structured() {
        let ss = syntax_set();

        // A `---`/`+++` unified diff classifies as a diff document (R-003).
        let patch = "--- a/f\n+++ b/f\n@@ -1 +1 @@\n-old\n+new\n";
        assert!(matches!(
            DocumentSyntax::detect(ss, None, None, patch),
            DocumentSyntax::Structured(lang) if lang == DIFF
        ));

        // A `diff --git` stream header classifies as a diff too.
        assert!(matches!(
            DocumentSyntax::detect(
                ss,
                None,
                None,
                "diff --git a/f b/f\nindex 123..456 100644\n",
            ),
            DocumentSyntax::Structured(lang) if lang == DIFF
        ));

        // A diff following a short tool-output header still classifies as
        // a diff, so its sections render line by line with correct
        // removed/added colouring instead of joining into prose.
        assert!(matches!(
            DocumentSyntax::detect(
                ss,
                None,
                None,
                "Edited src/main.rs:\n--- a/f\n+++ b/f\n@@ -1 +1 @@\n-old\n+new\n",
            ),
            DocumentSyntax::Structured(lang) if lang == DIFF
        ));

        // A timestamped severity line classifies as a log document (R-004).
        let log = "2026-12-02T16:00:00Z ERROR disk failure on /dev/sda\n";
        assert!(matches!(
            DocumentSyntax::detect(ss, None, None, log),
            DocumentSyntax::Structured(lang) if lang == LOG
        ));

        // An explicit structured tag routes the same way, overriding content.
        assert!(matches!(
            DocumentSyntax::detect(
                ss,
                Some("syslog"),
                Some(Path::new("notes.txt")),
                "just words\n"
            ),
            DocumentSyntax::Structured(lang) if lang == LOG
        ));

        // Plain and Markdown routing are preserved for ordinary documents.
        assert!(matches!(
            DocumentSyntax::detect(ss, None, Some(Path::new("notes.txt")), "just words\n"),
            DocumentSyntax::Plain
        ));
        assert!(matches!(
            DocumentSyntax::detect(ss, None, None, "# Title\n"),
            DocumentSyntax::Markdown
        ));
    }

    /// Strip ANSI escape sequences so the visible text can be compared.
    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut chars = s.chars();
        while let Some(c) = chars.next() {
            if c == '\x1b' {
                for next in chars.by_ref() {
                    if next == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    fn rendered_line<'a>(output: &'a str, needle: &str) -> &'a str {
        output
            .lines()
            .find(|line| strip_ansi(line).contains(needle))
            .unwrap_or_else(|| panic!("line containing {needle:?} not found in {output:?}"))
    }

    fn render_fence(language: &str, content: &str) -> String {
        let mut buf = Vec::new();
        crate::markdown::MarkdownRenderer::new()
            .render_markdown(&format!("```{language}\n{content}\n```"), &mut buf)
            .unwrap();
        String::from_utf8(buf).unwrap()
    }

    #[test]
    fn diff_hunk_and_changes_get_distinct_styles() {
        let content = "\
--- a/sample.rs
+++ b/sample.rs
@@ -1,3 +1,3 @@
 fn main() {
-    let x = 1;
+    let x = 2;
 }";
        let output = render_fence("diff", content);

        // The patch header, hunk coordinates, deletion and addition are all
        // present in the visible text, unchanged.
        for needle in [
            "--- a/sample.rs",
            "@@ -1,3 +1,3 @@",
            "-    let x = 1;",
            "+    let x = 2;",
        ] {
            assert!(
                strip_ansi(&output).contains(needle),
                "missing {needle:?} in {output:?}"
            );
        }

        // Each of the four roles carries a distinct SGR style. The renderer
        // emits SGR parameters as separate sequences (the shared Output
        // encoder splits `1;36` into `\x1b[1m\x1b[36m`), so the assertions
        // inspect individual parameters.
        let header = rendered_line(&output, "--- a/sample.rs");
        let hunk = rendered_line(&output, "@@ -1,3 +1,3 @@");
        let deletion = rendered_line(&output, "-    let x = 1;");
        let addition = rendered_line(&output, "+    let x = 2;");
        for (line, name) in [
            (header, "header"),
            (hunk, "hunk"),
            (deletion, "deletion"),
            (addition, "addition"),
        ] {
            assert!(
                line.contains("\x1b["),
                "{name} line must be styled: {line:?}"
            );
        }
        // Header is bold (1) + cyan (36); hunk is cyan (36) without bold.
        assert!(
            header.contains("\x1b[1m") && header.contains("\x1b[36m"),
            "header must be bold cyan: {header:?}"
        );
        assert!(
            hunk.contains("\x1b[36m") && !hunk.contains("\x1b[1m"),
            "hunk must be cyan, not bold: {hunk:?}"
        );
        assert!(
            deletion.contains("\x1b[31m") && !deletion.contains("\x1b[32m"),
            "deletion must be red, not green: {deletion:?}"
        );
        assert!(
            addition.contains("\x1b[32m") && !addition.contains("\x1b[31m"),
            "addition must be green, not red: {addition:?}"
        );

        // A context line stays visible too.
        assert!(
            strip_ansi(&output).contains("fn main() {"),
            "context line must be preserved: {output:?}"
        );
    }

    #[test]
    fn log_timestamp_and_severity_get_distinct_styles() {
        let content = "2026-12-02T16:00:00Z WARN service failed to bind port 8080";
        let output = render_fence("log", content);

        // The visible text is the source line, unmodified.
        assert!(
            strip_ansi(&output)
                .contains("2026-12-02T16:00:00Z WARN service failed to bind port 8080"),
            "log line text must be unchanged: {output:?}"
        );

        let line = rendered_line(&output, "2026-12-02T16:00:00Z WARN");
        // The timestamp is dimmed (SGR 2)…
        assert!(
            line.contains("\x1b[2m2026-12-02T16:00:00Z"),
            "timestamp must be dimmed: {line:?}"
        );
        // …and the severity token is styled yellow, directly at the token,
        // distinct from the dimmed timestamp.
        assert!(
            line.contains("\x1b[33mWARN"),
            "severity must be yellow: {line:?}"
        );
        // The dim sequence opens the timestamp and is reset before the
        // yellow severity. The dim must appear before the severity SGR, so
        // the timestamp run is dim while the severity token is yellow.
        let warn_index = line.find("WARN").expect("WARN present");
        let before_warn = &line[..warn_index];
        assert!(
            before_warn.ends_with("\x1b[33m"),
            "severity SGR must immediately precede WARN: {before_warn:?}"
        );
        let dim_index = before_warn.find("\x1b[2m").expect("dim SGR present");
        let sev_index = before_warn.find("\x1b[33m").expect("yellow SGR present");
        assert!(
            dim_index < sev_index,
            "timestamp must be dim before the severity is yellow: {before_warn:?}"
        );
        // The message that follows the severity is not given either the dim
        // timestamp style or the yellow severity style.
        let message = &line[warn_index + "WARN ".len()..];
        assert!(
            !message.starts_with("\x1b[2m") && !message.starts_with("\x1b[33m"),
            "message tail must not inherit timestamp or severity style: {message:?}"
        );
    }
}
