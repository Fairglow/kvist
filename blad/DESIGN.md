<!-- kvist-design-version: 1 -->

# Blad Design

Blad is Kvist's polyglot terminal viewer, streaming pager, and tool inspector. It provides syntax-highlighted, wrap-aware, searchable document viewing across Markdown, source code, unified diffs, structured logs, plain text, and agent tool execution payloads. Blad functions as both a standalone CLI application and an embedded Rust library (`blad.library/v1`).

## Design overview

Blad is structured around three core architectural pillars:

1. **Polyglot document detection and styling:** A unified rendering pipeline driven by a vendored `syntect` engine (`syntect = { version = "5.3", features = ["default-fancy"] }`) providing thematic highlighting across diverse programming languages and structured text formats.
2. **Terminal ergonomics and copy-paste cleanliness:** Explicit omission of right-edge vertical scrollbar glyphs, allowing clean terminal emulator text selection without character pollution, paired with continuous location reporting in the bottom status line.
3. **Decoupled library embedding (`blad.library/v1`):** A headless viewer abstraction (`DocumentViewer`) that renders directly into host-supplied Ratatui buffer viewports and handles forwarded keyboard and mouse events.

## Document Highlighting and Detection Pipeline

Blad categorizes input content into five document kinds:

```text
                           ┌─────────────────────────┐
                           │      Input Stream       │
                           └────────────┬────────────┘
                                        │
                       Explicit --syntax specified?
                                   /         \
                             YES  /           \  NO
                                 v             v
                    Use Specified Syntax   Inspect Path / Extension / Header
                                               │
                        ┌──────────────────────┼──────────────────────┐
                        │                      │                      │
                        v                      v                      v
                  Markdown (.md)        Unified Diff/Patch        Source Code
               - CommonMark AST          - Header inspection      - syntect extension
               - Inline math & tables    - Green/red line styling   lookup or shebang
               - Mermaid diagrams        - Hunk coordinate cyan   - Fallback: Plain text
```

### Detection Strategy

1. **Markdown:** Identified by `.md` extension, shebang, or explicit `--syntax markdown`. Processed through Blad's CommonMark AST pipeline with support for math notation, table layout, YAML/TOML frontmatter, and spatial Mermaid text diagrams.
2. **Source Code:** Detected by querying `syntect::parsing::SyntaxSet::find_syntax_by_extension`. If the extension is absent or unrecognized, Blad examines the first line using `find_syntax_by_first_line` to identify shebang lines (`#!/usr/bin/env python`, `#!/bin/sh`, etc.). If no syntax matches, it falls back to plain text.
3. **Unified Diffs and Patches:** Detected via `.diff`/`.patch` extensions or characteristic diff headers (`diff --git`, `--- a/`, `+++ b/`, `@@ -`). Lines starting with `+` are styled with green additions; `-` with red deletions; `@@` with cyan hunk coordinates; metadata headers with bold emphasis.
4. **Structured Logs:** Recognized via `.log` extension or regex matching on line prefixes (ISO 8601 timestamps and severity markers like `ERROR`, `WARN`, `INFO`, `DEBUG`). Severity tokens are styled with contextual colors and timestamps are dimmed.
5. **Plain Text:** Unstyled fallback providing word wrapping, line numbering, and full search support without corrupting escape sequences.

## Viewport Layout and Copy-Paste Cleanliness

Traditional terminal viewers render a vertical scrollbar (`█` or `│`) along the rightmost column. In modern terminal multiplexers and emulators, dragging a mouse across lines copies the characters in that column, corrupting code snippets and diffs.

Blad completely omits right-edge scrollbars:

- **Natural margin:** The rightmost column terminates in standard whitespace.
- **Location reporting:** Viewing position is calculated and displayed in the bottom status line:
  ```text
  [ 45.2%] L1-35/120 SCROLL
  ```
  - When the first line is visible, the indicator displays `TOP`.
  - When the final line is visible, the indicator displays `BOTTOM`.
  - During intermediate navigation, it displays `SCROLL` accompanied by exact line bounds and percentage offset.

## Tool Execution Inspection

Blad provides specialized formatting for agent tool execution payloads (invoked within Krona or via CLI inspection):

1. **Deterministic CLI Equivalency:** For every Kvist MCP tool call (`kvist.*`, `sovra.*`, `forma.*`), Blad maps parameters to the equivalent deterministic CLI invocation and renders an authoritative box header:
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
2. **Highlighted Arguments:** Tool parameters (JSON objects) are formatted with syntax-highlighted indentation.
3. **Diff and Stream Separation:** File edits render with unified diff highlighting. Standard output and standard error streams are rendered in distinct panels.

## Embedded Library Architecture (`blad.library/v1`)

Host environments (such as Krona tabs `F2`–`F11`) embed Blad directly into their rendering loops using `DocumentViewer`.

### Component Boundaries

- **Host Responsibilities:**
  - Owns the primary terminal event loop (`crossterm`).
  - Manages global shortcuts (`F1`–`F12`, `Ctrl+Tab`, `:commands`).
  - Allocates a rectangular `Viewport` (`top`, `left`, `width`, `height`).
  - Calls `DocumentViewer::render` during Ratatui draw passes.
- **Blad Responsibilities:**
  - Manages line caching, soft wrapping, and syntax tokenization.
  - Maintains scroll offsets, cursor positions, and search match coordinates.
  - Handles forwarded navigation events (`PageUp`, `Down`, `Home`, `/`, `n`).
  - Emits `EventOutcome` (`Handled`, `Ignored`, `ExitRequested`).

```rust
pub struct DocumentViewer {
    lines: Vec<RenderedLine>,
    syntax_set: SyntaxSet,
    theme: Theme,
    scroll_offset: usize,
    search_state: SearchState,
    options: ViewerOptions,
}
```

## Streaming Pager and Auto-Reload

When consuming piped input or monitoring active log files:

1. **Streaming Ingestion:** Input streams append lines into a ring buffer.
2. **Auto-Following:** When scrolled to the bottom (`BOTTOM`), new lines automatically scroll into view.
3. **Manual Override:** When the operator scrolls upward to inspect earlier content, auto-following pauses immediately. Pressing `G` (or Page Down to the end) re-engages live tracking.
4. **Filesystem Watcher:** For open files, Blad tracks file modification timestamps and reloads changed content asynchronously while anchoring the operator's current line offset.

## Unified Configuration and Theming

Blad participates in the unified XDG configuration hierarchy:

- Preferences (`theme`, `scrollbar`, `line_numbers`, `wrap`) are read from `$XDG_CONFIG_HOME/kvist/config.toml` or `/etc/kvist/config.toml`.
- Themes are resolved from `$XDG_CONFIG_HOME/kvist/themes/<name>.toml` or `/etc/kvist/themes/<name>.toml`.
- Standalone execution never writes `.kvist/` directories to disk. Pre-compiled syntect syntax definition caches are kept in `$XDG_CACHE_HOME/kvist/syntax_cache/`.
