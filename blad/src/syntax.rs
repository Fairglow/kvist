//! Syntect syntax selection with explicit-over-file-extension precedence.
//!
//! Shared syntect assets and the language-alias resolution that fenced-code
//! tags already use are reused here so the explicit override and the
//! automatic selection draw from one place.

use std::sync::OnceLock;
use syntect::parsing::{SyntaxReference, SyntaxSet};

pub(crate) fn syntax_set() -> &'static SyntaxSet {
    static SYNTAXES: OnceLock<SyntaxSet> = OnceLock::new();
    SYNTAXES.get_or_init(SyntaxSet::load_defaults_newlines)
}

/// Resolve the syntax for a supplied fenced-code tag and a file path.
///
/// Precedence (CONTRACT.md "Document highlighting"): an explicitly supplied
/// syntax tag wins over the file extension; the tag alone is the supplied
/// syntax, and the path's extension is only the automatic fallback. An
/// unresolved tag falls back to the extension match, and both falling through
/// resolves to plain text.
pub(crate) fn select_syntax<'a>(
    ss: &'a SyntaxSet,
    explicit_tag: &str,
    path: &str,
) -> Option<&'a SyntaxReference> {
    let explicit = explicit_tag.trim();
    if !explicit.is_empty()
        && let Some(syntax) = find_by_tag(ss, explicit)
    {
        return Some(syntax);
    }

    let extension = path
        .rsplit('/')
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .map(|(_, extension)| extension)
        .filter(|extension| !extension.is_empty());
    if let Some(extension) = extension
        && let Some(syntax) = find_by_tag(ss, extension)
    {
        return Some(syntax);
    }

    ss.find_syntax_by_name("Plain Text")
        .or_else(|| ss.syntaxes().first())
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

    let upper = tag.to_uppercase();
    ss.find_syntax_by_name(&upper)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_syntax_overrides_file_extension() {
        let ss = syntax_set();

        // No explicit selection: the `.rs` extension selects Rust.
        let automatic = select_syntax(ss, "", "sample.rs").unwrap();
        assert_eq!(automatic.name, "Rust");

        // The same path with an explicit Python selection stays Python.
        let explicit = select_syntax(ss, "python", "sample.rs").unwrap();
        assert_eq!(explicit.name, "Python");

        // The explicit selection must override the automatic one for the
        // same path, not merely both resolve.
        assert_ne!(
            explicit.name, automatic.name,
            "explicit Python selection must override the automatic Rust selection"
        );
    }

    #[test]
    fn unresolved_tag_falls_back_to_extension() {
        let ss = syntax_set();

        let fallback = select_syntax(ss, "no-such-lang", "sample.rs").unwrap();
        assert_eq!(fallback.name, "Rust");

        // Neither the tag nor any path extension resolves: plain text.
        let plain = select_syntax(ss, "", "").unwrap();
        assert_eq!(plain.name, "Plain Text");
    }
}
