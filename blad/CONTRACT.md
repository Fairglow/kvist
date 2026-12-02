<!-- kvist-contract-version: 1 -->

# Blad Contract

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Boundary and ownership

The crates.io package is `kvist-blad`; the installed executable and imported
Rust library are both `blad`. Rust 1.95 is the supported compiler minimum.

- **Component ID:** `kvist.blad`
- **Contract IDs:** `blad.cli/v1`, `blad.library/v1`
- **Owner:** Blad component
- **Consumers:** Human CLI users, terminal interface hosts (Krona/Skott), scripts, and automation

Blad is Kvist's polyglot terminal viewer, streaming pager, and tool inspector. It owns document parsing, syntax highlighting, layout presentation, interactive navigation, and viewport rendering. It does not own session creation, workflow orchestration, or task execution.

## Provided interfaces

### 1. Command-Line Interface (`blad.cli/v1`)

The `blad` executable provides:

- `blad [OPTIONS] <FILE>...` — Open one or more files in tabbed viewing order.
- `blad --line-numbers` / `-n` — Enable left-margin line numbering.
- `blad --syntax <SYNTAX>` — Override automatic syntax detection explicitly.
- `blad --theme <THEME>` — Specify active color theme.
- `blad --dump` — Render formatted text directly to standard output without starting an interactive viewer.
- `blad --version` / `-V` — Display package version without opening files.
- `blad list [--limit <N>]` — List recorded session transcripts and metadata.
- `blad session <ID-OR-PATH>` — View a specific session transcript or snapshot.
- `blad export <ID> [--output <FILE>]` — Export a session transcript to a combined Markdown document.

Piping data into `blad` via standard input when connected to a terminal automatically engages the streaming pager. When standard output is redirected or piped, Blad defaults to plain-text rendering equivalent to `--dump`.

### 2. Library Embedding API (`blad.library/v1`)

The `blad` crate exports the `blad.library/v1` API for embedding viewers directly into terminal host applications:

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

pub enum EventOutcome {
    Handled,
    Ignored,
    ExitRequested,
}

pub struct DocumentViewer { /* private fields */ }

impl DocumentViewer {
    pub fn from_text(content: &str, options: ViewerOptions) -> Self;
    pub fn from_file(path: &std::path::Path, options: ViewerOptions) -> std::io::Result<Self>;

    pub fn render(&mut self, viewport: Viewport, buf: &mut ratatui::buffer::Buffer);
    pub fn handle_event(&mut self, event: &crossterm::event::Event) -> EventOutcome;
    pub fn location_summary(&self) -> String;
}
```

The host application retains ownership of the primary terminal event loop and allocates sub-viewports to `DocumentViewer`. Global host shortcuts (such as `F1`–`F12`, `Ctrl+Tab`, or host command prefixes) MUST NOT be consumed by `handle_event`.

## Presentation and Ergonomics Contract

1. **Absence of vertical scrollbars:**
   Rendered viewports MUST NOT draw a right-edge vertical scrollbar (`█`, `│`, or equivalent column glyphs). The rightmost cell of each rendered line MUST terminate in natural whitespace. This guarantees that multi-line mouse selection inside a terminal emulator copies unmodified text without scrollbar characters or border corruption.
2. **Window location indicator:**
   The bottom status line MUST display viewing position according to the canonical specification:
   `[ <percentage>%] L<start>-<end>/<total> <STATUS>`
   - `<percentage>`: Calculated viewport progression (0.0% to 100.0%).
   - `<start>-<end>/<total>`: Currently visible 1-based line bounds over total line count.
   - `<STATUS>`: `TOP` when `<start> == 1`, `BOTTOM` when `<end> == <total>`, or `SCROLL` otherwise.
3. **Tool inspection formatting:**
   When rendering tool execution records:
   - Tool arguments MUST be displayed with syntax-highlighted JSON formatting.
   - Code edits and patches MUST be displayed with unified diff syntax highlighting.
   - For all Kvist MCP tool operations (`kvist.*`, `sovra.*`, `forma.*`), the viewer MUST display a header containing the exact deterministic CLI equivalent command.

## Document Highlighting and Detection

Blad classifies and styles documents using `syntect` with the following precedence:

| Document Kind            | Detection Method                                                                                    | Syntax Engine                                                                             |
| ------------------------ | --------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------- |
| **Markdown**             | File extension `.md`, shebang, or explicit `--syntax markdown`                                      | CommonMark renderer with inline math, tables, YAML/TOML frontmatter, and Mermaid diagrams |
| **Source code**          | Extension matching via `find_syntax_by_extension`, shebang matching via `find_syntax_by_first_line` | `syntect` syntax set with theme styling                                                   |
| **Unified diff / Patch** | File extension `.diff`/`.patch` or header match (`diff --git`, `--- a/`, `+++ b/`, `@@`)            | Diff syntax highlighting (`+` green, `-` red, `@@` cyan)                                  |
| **Log files**            | File extension `.log` or ISO timestamp/level pattern match                                          | Log syntax highlighting (severity coloring and dimmed timestamps)                         |
| **Plain text**           | Fallback when no match is detected                                                                  | Unstyled text with soft wrapping and line numbering                                       |

## Configuration and State Routing

Blad complies strictly with the Kvist unified configuration hierarchy and scope-aware runtime state routing:

### Configuration Resolution

Configuration values merge in descending order:

1. Command-line flags (`--theme`, `--line-numbers`, `--syntax`).
2. Environment variables (`KVIST_THEME`, `KVIST_CONFIG`).
3. Project override: `<project_root>/.kvist/config.toml` (when inside a project).
4. Project contract: `<project_root>/kvist.toml` (when inside a project).
5. User configuration: `$XDG_CONFIG_HOME/kvist/config.toml` (defaults to `~/.config/kvist/config.toml`).
6. System configuration: `/etc/kvist/config.toml` (and `$XDG_CONFIG_DIRS/kvist/config.toml`).
7. Compiled-in defaults.

Theme files are resolved from `$XDG_CONFIG_HOME/kvist/themes/<name>.toml` and `/etc/kvist/themes/<name>.toml`.

### Runtime State Routing

- **Standalone execution:** Blad MUST NOT create or mutate `.kvist/` directories when executed outside a project root. Syntax indexes and compilation caches are stored in `$XDG_CACHE_HOME/kvist/syntax_cache/`.
- **Project execution:** Diagnostic logs are directed to `<project_root>/.kvist/logs/blad.log`.

## Verification and Conformance

Contract conformance is verified through automated test suites:

- Polyglot document detection and rendering assertions across all supported formats.
- Copy-paste cleanliness assertions verifying absence of scrollbar glyphs across viewports.
- Library embedding verification rendering into Ratatui test buffers.
- Unified configuration merging and zero-pollution checks during standalone execution.
