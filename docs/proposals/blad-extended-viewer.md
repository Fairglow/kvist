# Blad: Extended Polyglot Terminal Viewer and Tool Inspector

**Status:** Proposal for human review, extending Blad (`kvist-blad`) beyond
Markdown to support source code, diffs, patches, logs, plain text, and tool
inspection.

## Motivation and Scope

[Blad](../../blad/README.md) is currently Kvist's terminal Markdown renderer and
streaming pager with syntax highlighting, search, and native Mermaid text
diagrams. In [Krona](skott-kvist-mcp.md), the operator and the `navigator` agent
frequently need to inspect non-Markdown project artifacts:
- Source code files (`.rs`, `.py`, `.go`, `.toml`, etc.) during investigation.
- Unified diff and patch files (`.diff`, `.patch`, git diffs) during review.
- System and test execution logs with timestamp and severity annotations.
- Tool input parameters and execution outputs produced during agent runs.
- Plain text files without markdown parsing overhead.

Instead of spawning external pagers (`less`), delegating to external terminal
editors, or having Skott implement an ad-hoc viewer, **Blad is extended into
Kvist's universal terminal viewer**. It provides syntax-highlighted, wrap-aware,
searchable viewing across all common project artifacts through both the standalone
`blad` CLI and the embedded library API (`blad.library/v1`).

## Document Detection and Highlighting

Blad leverages its existing vendored `syntect` engine (`syntect = { version = "5.3", features = ["default-fancy"] }`)
to detect content types and apply thematic syntax highlighting:

| Document Kind | Detection Strategy | Highlighting & Presentation |
| --- | --- | --- |
| **Markdown** (`.md`) | File extension, shebang, or explicit flag | Full CommonMark rendering, tables, strikethrough, task lists, math, and spatial Mermaid text diagrams. |
| **Source code** (`.rs`, `.py`, `.go`, `.ts`, `.c`, `.toml`, `.json`, etc.) | 1. `find_syntax_by_extension`<br>2. `find_syntax_by_first_line` (shebang)<br>3. Fallback to plain text | Syntactic highlighting using active theme; line numbering along left margin; soft wrapping or horizontal panning; non-blocking search (`/`). |
| **Diff / Patch** (`.diff`, `.patch`, git diffs) | File extension, header detection (`diff --git`, `--- a/`, `+++ b/`, `@@`) | Color-coded additions (`+` green), deletions (`-` red), hunk headers (`@@` cyan), and metadata headers (`bold`). |
| **Log files** (`.log`, streaming logs) | Extension or regex header match (ISO timestamps, `INFO`, `WARN`, `ERROR`, `DEBUG`) | Severity highlighting (Error in red, Warning in yellow, Info in blue); dimmed timestamps; bold log messages. |
| **Plain text** (`.txt`, unknown) | Fallback when no syntax matches | Clean terminal rendering with soft word wrapping, line numbers, and search; no escape sequence corruption. |

Detection is fully automatic by default, with an explicit override flag on the CLI
(`blad --syntax <syntax_name> <file>`) and a parameter in the library API.

## Tool Input and Output Inspection

When driving tasks or investigating blockers, Krona's navigator or the operator can
inspect tool invocations through Blad:

1. **Structured Input/Output Viewing:**
   - Tool call arguments (e.g. JSON payloads) are pretty-printed with syntax highlighting.
   - File edits and diff payloads are automatically recognized and rendered with unified diff highlighting.
   - Standard output and error streams are distinguished and presented cleanly.
2. **Deterministic CLI Equivalency:**
   - For every Kvist MCP tool call (`kvist.*`, `sovra.*`, `forma.*`), Blad renders a
     header displaying the equivalent deterministic CLI invocation:
     ```text
     ┌─ Tool Call: kvist.task_get ───────────────────────────────────────────────┐
     │ Equivalent CLI: kvist task show acp-auth -c sav                           │
     ├───────────────────────────────────────────────────────────────────────────┤
     │ Parameters:                                                               │
     │ {                                                                         │
     │   "component": "sav",                                                     │
     │   "task_id": "acp-auth"                                                   │
     │ }                                                                         │
     └───────────────────────────────────────────────────────────────────────────┘
     ```
   - This provides transparency into model actions and trains the operator on
     the headless command set.

## Viewing Ergonomics and Copy-Paste Cleanliness

Blad's presentation is specifically engineered for ergonomic terminal use and
clean copy-pasting:

- **No vertical scrollbar:** Blad omits a right-edge vertical scrollbar (`█` or `│`).
  The right edge terminates in natural whitespace, ensuring that mouse text
  selection across multiple lines in a terminal emulator copies clean text without
  scrollbar glyphs or border noise.
- **Window location indicator:** Viewing position is displayed in the bottom
  status line:
  `[ 45.2%] L1-35/120 SCROLL` (using `TOP` when at the head, `BOTTOM` at the end,
  and `SCROLL` with percentage when navigating).
- **Navigation parity:** Keybindings (`PageUp`, `PageDown`, `Up`, `Down`, `Home`,
  `End`, `/` for search, `n`/`N` for next/previous match) operate identically
  across all document types.

## Library API for Skott Tab Embedding (`blad.library/v1`)

Skott embeds Blad directly into Krona's `F2`–`F11` tabs without running child processes
or secondary pseudo-terminals:

```rust
pub struct Viewport {
    pub top: u16,
    pub left: u16,
    pub width: u16,
    pub height: u16,
}

pub struct ViewerOptions {
    pub syntax: Option<String>,
    pub show_line_numbers: bool,
    pub theme: String,
    pub wrap: bool,
}

pub struct DocumentViewer {
    // Manages document content, parsed lines, syntax highlighting cache,
    // scroll offset, search matches, and footer state.
}

impl DocumentViewer {
    pub fn from_text(content: &str, options: ViewerOptions) -> Self;
    pub fn from_file(path: &Path, options: ViewerOptions) -> io::Result<Self>;
    
    /// Render current view directly into Ratatui buffer or terminal viewport.
    pub fn render(&mut self, viewport: Viewport, buf: &mut ratatui::buffer::Buffer);
    
    /// Handle keyboard/mouse events forwarded by Skott's event loop.
    pub fn handle_event(&mut self, event: &crossterm::event::Event) -> EventOutcome;
    
    /// Return current window location summary (e.g. "[ 45.2%] L1-35/120 SCROLL").
    pub fn location_summary(&self) -> String;
}
```

The host owns the overall terminal event loop, allocating sub-viewports to Blad
and forwarding navigation keys while retaining global shortcuts (`F1`–`F12`,
`Ctrl+Tab`, `:tabs`).

## Delivery and Verification

Deliver extended Blad functionality in three phases:
1. **Polyglot document support in CLI (`blad`):** Extend `src/main.rs` and `src/viewer.rs`
   to load syntax definitions from `syntect::parsing::SyntaxSet` for source code, diffs,
   patches, and logs. Verify syntax detection, line numbers, and search across sample
   files (`tests/fixtures/`).
2. **Tool inspection formatters:** Implement pretty-printers for MCP tool input/output
   and CLI command mappings with diff and JSON highlighting.
3. **Public `DocumentViewer` library API (`blad.library/v1`):** Refactor the interactive
   pager to export `DocumentViewer` accepting an external viewport and buffer, verified
   via contract tests with Skott embedding fixtures.
