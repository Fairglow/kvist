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
