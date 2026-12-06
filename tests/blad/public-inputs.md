# Blad public-contract test inputs

## R-009 and R-010: tool call inspection

Use the library, not `blad --dump`: no standalone CLI accepts a structured
tool record. The downstream imports are `blad::display::{ToolCallRecord,
render_tool_record}` and `blad::RenderOptions`. The interface is:

```rust
pub struct ToolCallRecord<'a> {
    pub name: &'a str,
    pub arguments: &'a str,
    pub patch: Option<&'a str>,
    pub stdout: Option<&'a str>,
    pub stderr: Option<&'a str>,
}

pub fn render_tool_record(
    record: &ToolCallRecord<'_>,
    options: &RenderOptions,
    output: &mut impl std::io::Write,
) -> std::io::Result<()>;
```

Render to a `Vec<u8>` with `RenderOptions::default()`. Use `kvist.task_list`
with a JSON object, a short unified diff, and distinct output and error
markers. The visible heading is `Tool Call: kvist.task_list` followed by
`Equivalent CLI: kvist task list`. Look for `Parameters:`, `Patch:`, `stdout:`
and `stderr:` in order, with the correct content and styling in each section.
The output streams need not end with a newline; they must not run into each
other. An unrelated non-Kvist tool has no equivalent CLI heading.

This is one concrete equivalence fixture, not the full Kvist tool catalogue.
Do not derive a command from a prefix or a hard-coded example for a different
invocation. Report coverage gaps or failed assertions distinctly.

## R-021 through R-023: standalone configuration and themes

Use a private working directory with a Markdown file containing
`# Fixture heading`. Set `XDG_CONFIG_HOME` to a private absolute directory
and `KVIST_SYSTEM_CONFIG_DIR` to a separate empty directory in the fixture
instead of reading the host's `/etc`. With neither configuration file
present, render the document successfully and save its default styling.

Write `$XDG_CONFIG_HOME/kvist/config.toml`:

```toml
[ui]
custom_theme = "fixture"
```

Write `$XDG_CONFIG_HOME/kvist/themes/fixture.toml`:

```toml
[palette]
heading = "#ff00aa"
```

Run `blad --color always document.md` with `TERM=xterm-256color`,
`COLORTERM=truecolor`, and `NO_COLOR` unset. The heading text should have RGB
foreground `(255, 0, 170)` (SGR `38;2;255;0;170`, possibly combined with
other attributes). The `StyledOutput` helper can check the style on the text
without depending on escape sequence ordering. Do not use `--dump`, which
selects plain output. Rerun with `--theme dark` and check the explicit theme
overrides the custom color. Check that startup creates no `.kvist` in the
working directory or configuration roots and does not change the fixtures.
