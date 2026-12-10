# Blad

A universal polyglot terminal viewer, streaming pager, and tool inspector with tabbed browsing, link navigation, regex search, and thematic syntax highlighting. Blad renders Markdown documents, source code, unified diffs, structured logs, plain text, and agent tool execution payloads directly in the terminal — no browser, no network, and no project initialization required.

Blad functions both as a standalone CLI executable (`blad`) and as an embedded Rust library (`blad.library/v1`) powering document inspection across Kvist workspaces.

## Features

- **Polyglot document rendering** — Native syntax highlighting and structural rendering across multiple document formats:
  - **Markdown (`.md`)** — CommonMark rendering, tables, task lists, strikethrough, math notation, YAML/TOML frontmatter, and spatial Mermaid text diagrams.
  - **Source code** — Automatic syntax detection for Rust, Python, Go, TypeScript, C/C++, TOML, JSON, and dozens of languages via the vendored `syntect` engine; optional line numbering along the left margin.
  - **Unified diffs and patches (`.diff`, `.patch`)** — Color-coded additions, deletions, hunk coordinates, and patch metadata.
  - **Structured logs (`.log`)** — Timestamp dimming, log level severity coloring (error, warn, info, debug), and message formatting.
  - **Plain text (`.txt`)** — Clean terminal rendering with soft word wrapping, line numbers, and search without escape-sequence corruption.
- **Trusted input formats** — `--input-format <FORMAT>` (and `blad::InputFormat` in the library) trusts an explicit format — `markdown`, `plain`, `diff`, `log`, or any bundled syntect grammar — instead of detecting it. Detection needs a recognizable filename, shebang or content; a pipe has neither, so streaming input can name its format up front. Unknown formats fail explicitly rather than being guessed.
- **Clean copy-paste ergonomics** — Blad deliberately omits a right-edge vertical scrollbar (`█` or `│`). The right edge terminates in natural terminal whitespace, ensuring mouse text selections across multiple lines copy clean, unmodified text without scrollbar glyphs or border artifacts. Viewing position is continuously reported in the bottom status line: `[ 45.2%] L1-35/120 SCROLL`.
- **Tool input and output inspection** — Formats agent tool calls with syntax-highlighted JSON arguments, unified diff payloads, separated stdout/stderr streams, and deterministic CLI command equivalency headers (`kvist.*`, `sovra.*`, `forma.*`).
- **Tabbed browsing** — Open multiple documents simultaneously, switch tabs instantly, and navigate through browsing history.
- **Interactive navigation** — Keyboard navigation (arrows, Page Up/Down, Home/End, Vim-style `j`/`k`, `g`/`G`, `d`/`u`), mouse wheel scrolling, heading jumping, and spatial link selection.
- **Search** — Fast, non-blocking forward regex search (`/`), match highlighting, and instant jumping (`n`/`N`).
- **Unified XDG theming** — Dark, light, and terminal-native themes; automatically loads user and system themes from `$XDG_CONFIG_HOME/kvist/themes/` and `/etc/kvist/themes/`.
- **Editor integration** — Press `e` in the viewer to open any document in the configured external editor and automatically reload changes upon return.
- **Automatic reload** — Watches active files for modifications and updates the viewport while preserving exact scroll position; inactive tabs refresh immediately when revisited.
- **Streaming pager** — Pipe unbounded or live command output into an interactive viewer; scrolling back pauses auto-following, and pressing `G` resumes live streaming.
- **Non-interactive dump** — Output formatted, rendered text to stdout with `--dump` for scripting, piping, or headless consumption.
- **Embedded library API (`blad.library/v1`)** — Direct integration into terminal application event loops, rendering into Ratatui viewports without spawning subprocesses or pseudo-terminals.

## Quick Start

```bash
# View a Markdown document
blad README.md

# View source code with line numbers
blad --line-numbers src/main.rs

# View unified diffs or git patches
blad git-diff.patch
git diff | blad

# View system or runtime logs
blad /var/log/syslog
blad .kvist/logs/kvist.log

# Open multiple files in tabbed mode
blad README.md src/lib.rs Cargo.toml

# Override automatic syntax detection explicitly
blad --syntax python script-without-extension

# Trust an explicit input format instead of detecting it
# (streaming input has no filename or recognizable content to detect)
cat events.json | blad --input-format json
journalctl -f | blad --input-format log
git diff | blad --input-format diff

# Pipe live command output into the streaming pager
tail -f .kvist/logs/sav.log | blad

# Plain-text dump without interactive terminal viewer
blad --dump README.md > rendered.txt
```

## Tool Inspection Presentation

When inspecting agent tool executions (e.g. within Krona workspace tabs), Blad provides structured visualization showing the deterministic CLI command equivalent alongside highlighted arguments:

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

## Configuration and Theming

Blad operates standalone with zero prior initialization, falling back gracefully to built-in terminal defaults when no configuration is present.

When available, Blad adheres to the Kvist unified configuration hierarchy:

- **User configuration:** `$XDG_CONFIG_HOME/kvist/config.toml` (default `~/.config/kvist/config.toml`)
- **System configuration:** `/etc/kvist/config.toml`
- **Themes:** `$XDG_CONFIG_HOME/kvist/themes/<theme>.toml` or `/etc/kvist/themes/<theme>.toml`

```toml
# Example $XDG_CONFIG_HOME/kvist/config.toml
[ui]
theme = "dark"
scrollbar = false                 # Clean terminal copy-paste without right-margin artifacts
line_numbers = true
wrap = true
```

## Embedded Library API (`blad.library/v1`)

Host applications embed Blad directly into custom Ratatui terminal interfaces via `blad.library/v1`:

```rust
use blad::{DocumentViewer, ViewerOptions, Viewport};

// Instantiate viewer for any supported document or text payload
let options = ViewerOptions {
    syntax: Some("markdown".to_string()),
    show_line_numbers: false,
    theme: "dark".to_string(),
    wrap: true,
};

let mut viewer = DocumentViewer::from_file(path, options)?;

// Render directly into an existing Ratatui buffer
viewer.render(
    Viewport { top: 0, left: 0, width: 80, height: 24 },
    &mut buffer,
);

// Delegate keyboard and mouse events from the host event loop
let outcome = viewer.handle_event(&event);
```

## Documentation

- [Requirements](REQUIREMENTS.md) — Functional and non-functional requirements
- [Contract](CONTRACT.md) — CLI, library embedding, and presentation contracts
- [Design](DESIGN.md) — Architecture, syntect highlighting, and layout mechanics
- [User's Guide](docs/USAGE.md) — Complete options, rendering profiles, limits and troubleshooting
- [Feature Showcase](docs/EXAMPLES.md) — A live document exercising the rendering profile
- [Releasing](docs/RELEASING.md) — Release gates, verification and publication workflow
- [Changelog](CHANGELOG.md) — Version history
