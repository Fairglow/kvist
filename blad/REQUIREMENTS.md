<!-- kvist-requirements-version: 1 -->

# Blad Requirements

## Purpose and scope

Blad is Kvist's universal polyglot terminal viewer, streaming pager, and tool inspector. It renders Markdown documents, source code, unified diffs, structured logs, plain text, and agent tool execution payloads directly in the terminal with rich formatting, thematic syntax highlighting, interactive navigation, and search.

Blad operates as both a standalone, zero-setup CLI utility and an embedded Rust library (`blad.library/v1`) providing viewport rendering directly into terminal interface buffers.

## Stakeholders and concerns

- **Operators and developers:** Require fast, accurate rendering of project documents, code, diffs, and logs with smooth keyboard navigation, non-blocking search, and uncorrupted copy-paste ergonomics.
- **Navigator and workspace agents:** Require high-fidelity structured inspection of tool inputs and outputs, paired with deterministic CLI equivalency mappings.
- **Terminal interface hosts:** Require a zero-overhead library embedding API to render documents inside Ratatui views without launching child processes or secondary pseudo-terminals.
- **Automation and scripts:** Require headless plain-text dump facilities for reliable script piping.

## Functional requirements

### Polyglot Document Viewing

1. **R-001 Markdown rendering:** Blad renders CommonMark documents with syntax-highlighted code blocks, tables, task lists, strikethrough, math notation, YAML/TOML frontmatter, and spatial Mermaid text diagrams.
2. **R-002 Source code highlighting:** Blad detects source languages using file extensions or shebang lines via `syntect` and renders them with thematic syntax highlighting, soft word wrapping, and optional left-margin line numbering.
3. **R-003 Unified diff and patch rendering:** Blad identifies unified diffs and patch streams, applying color-coded styling to added lines (`+`), deleted lines (`-`), hunk coordinates (`@@`), and patch headers.
4. **R-004 Structured log viewing:** Blad parses and highlights system and runtime logs, color-coding log severity levels (error, warn, info, debug) and dimming ISO timestamps.
5. **R-005 Plain text viewing:** Blad renders plain text files cleanly, avoiding escape-sequence corruption while supporting wrapping, line numbers, and search.
6. **R-006 Syntax override:** Users can override automatic detection using `--syntax <SYNTAX>` on the CLI or through `ViewerOptions.syntax` in the library API. An explicit `--input-format <FORMAT>` selection is trusted instead of detected — it wins over every automatic route and fails explicitly on an unknown tag — through `blad::InputFormat` in the library API.

### Clean Viewing Ergonomics

7. **R-007 Omission of vertical scrollbar:** Blad omits a right-edge vertical scrollbar (`█` or `│`). The right edge terminates in natural terminal whitespace to guarantee that multi-line mouse selection in a terminal emulator copies clean text without border glyphs or scrollbar artifacts.
8. **R-008 Window location indicator:** Blad continuously displays current viewing position in the status line following the standard format: `[ <percentage>%] L<start>-<end>/<total> <STATUS>` (where `<STATUS>` is `TOP`, `BOTTOM`, or `SCROLL`).

### Tool Input and Output Inspection

**R-027 Shared output projection:** Blad provides hosts with a single path
for human output: render complete JSON documents as YAML, default untyped
text to Markdown, and honor explicit formats including logs for stderr.
Selected YAML prose fields support the same Markdown and Mermaid rendering
as documents. Rendering must not change source data or emit ANSI when the
host selects plain output.

9. **R-009 Structured payload formatting:** Blad presents structured tool payloads as highlighted YAML, file edits with unified diff highlighting, and separated stdout/stderr streams. Hosts and CLI users can opt in to Markdown presentation for named YAML prose fields without reinterpreting keys or other scalar values.
10. **R-010 Deterministic CLI equivalency headers:** For Kvist MCP tool calls (`kvist.*`, `sovra.*`, `forma.*`), Blad renders a structured header showing the equivalent deterministic CLI command invocation.

### Interactive Viewer and Navigation

11. **R-011 Keyboard navigation:** Users can navigate using directional arrows, Page Up/Down, Home/End, Vim keybindings (`k`/`j` line navigation, `u`/`d` half-page jumps, `g`/`G` top/bottom jumps).
12. **R-012 Mouse scrolling:** Blad handles mouse wheel scrolling events in supporting terminal environments.
13. **R-013 Regex search:** Users can trigger forward search with `/`, input regular expressions, highlight matching occurrences, and cycle forward (`n`) and backward (`N`) through results.
14. **R-014 Tabbed browsing:** Users can open multiple files simultaneously, switch between open tabs, and navigate document history.
15. **R-015 External editor integration:** Users can press `e` in the viewer to invoke the configured external editor on the active file and re-render the file upon return.
16. **R-016 Live file reload:** Blad detects filesystem updates to opened documents and automatically refreshes content while preserving current scroll and cursor offsets.

### Paging and Output Modes

17. **R-017 Streaming stdin pager:** Blad streams unbounded input from standard input in an interactive terminal; manual scrolling up pauses auto-following, and pressing `G` resumes live streaming.
18. **R-018 Plain output dump:** When invoked with `--dump`, Blad renders formatted text directly to stdout without initializing an interactive terminal interface.

### Embedded Library API (`blad.library/v1`)

19. **R-019 Host viewport rendering:** The library provides `DocumentViewer`, accepting document content and `ViewerOptions`, and renders directly into an existing Ratatui `Buffer` within a defined `Viewport`.
    Host-owned text MUST accept a source name or resolved format and shared
    display settings, applying normal file syntax precedence without reading
    a path or independently loading a theme.
20. **R-020 Event handling delegation:** `DocumentViewer` consumes forwarded keyboard and mouse events from the host terminal event loop and returns structured `EventOutcome` signals without intercepting global host shortcuts.

### Configuration and Theming

21. **R-021 Standalone zero-setup execution:** Blad executes standalone without requiring an initialized project, configuration files, or external network connectivity.
22. **R-022 XDG configuration loading:** When available, Blad loads user configuration from `$XDG_CONFIG_HOME/kvist/config.toml` (and `/etc/kvist/config.toml`), applying theme selections and UI preferences. Malformed or unreadable configuration must not suppress other valid layers or go unreported.
23. **R-023 Custom theme resolution:** Blad resolves custom theme definitions from `$XDG_CONFIG_HOME/kvist/themes/<theme>.toml` and `/etc/kvist/themes/<theme>.toml`.
    An unusable configured theme must not prevent rendering or go unreported.

### Session and Transcript Inspection

24. **R-024 Session listing:** Users can list recorded sessions with associated metadata (session ID, model, status, message count).
25. **R-025 Transcript viewing:** Users can view completed session transcripts and active snapshot segments with full CommonMark rendering.
26. **R-026 Transcript export:** Users can export structured session transcripts to combined Markdown files.

## Quality requirements and constraints

- **Performance:** Initial document parsing and first-frame rendering must complete within 20 milliseconds for typical source and markdown files (< 1 MiB).
- **Memory safety:** Bounded memory utilization during streaming; streaming ring buffer limits prevent runaway process growth.
- **Portability:** Built for standard Linux terminal environments using pure Rust terminal rendering without external C dependencies or dynamic web engines.
- **Zero pollution:** Executing Blad in standalone mode on arbitrary system paths must never create `.kvist/` directories or write ephemeral state outside standard XDG directories.

## Acceptance and traceability

- Standalone CLI tests distinguish missing, malformed, and invalid configured
  theme files from invalid explicit requests and valid overrides.

- Polyglot document detection and rendering assertions cover R-001 through R-006.
- Copy-paste cleanliness tests assert that no vertical scrollbar characters or border glyphs appear on the right edge, covering R-007.
- Viewport position reporting tests verify the status line indicator format, covering R-008.
- Structured tool call and CLI equivalency tests verify R-009 and R-010.
- Library embedding contract tests verify Ratatui buffer rendering and event forwarding, covering R-019 and R-020.
- Standalone zero-setup and XDG configuration tests verify R-021 through R-023.
