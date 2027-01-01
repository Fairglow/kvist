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
- `blad --syntax <SYNTAX>` — Override the highlighting grammar used by detection; an unrecognized tag renders plain.
- `blad --input-format <FORMAT>` — Trust an explicit input format (markdown, plain, diff, log, or any bundled syntax) instead of detecting it; unknown formats fail before reading input. Wins over `--syntax` and all automatic routes.
- `blad --theme <THEME>` — Specify active color theme.
- `blad --dump` — Render formatted text directly to standard output without starting an interactive viewer. Output is plain unless `--color always` is explicit.
- `blad --version` / `-V` — Display package version without opening files.

Piping data into `blad` via standard input when connected to a terminal automatically engages the streaming pager. When standard output is redirected or piped, Blad defaults to plain-text rendering equivalent to `--dump`.

### 2. Library Embedding API (`blad.library/v1`)

See the [Blad Rust API](../target/doc/blad/index.html) for viewer constructors,
configuration, rendering, and event types. Create a viewer from the input the
host owns and render it into a host-allocated sub-viewport. The host retains
the terminal event loop and routes global shortcuts before forwarding viewer
events. Global host shortcuts (such as `F1`–`F12`, `Ctrl+Tab`, or host command
prefixes) MUST NOT be consumed by `handle_event`.

For application output, hosts can render an explicit input format or use the
human-output projection. The latter recognizes complete JSON objects and
arrays, or any JSON value in a `json` fence, and otherwise renders Markdown.
When the host already has JSON data it can project that value directly, even
for a scalar. YAML Markdown fields are opt-in. Use log rendering for
diagnostics, not the human stdout heuristic. Explicit file/source viewing
retains its own format selection.

For scoped inspection, pass already-read text with its source name or known
format and the host's resolved display settings. The source name participates
in detection only: Blad does not open it or resolve a separate theme. The
host owns document identity, refresh, authority, and frame navigation.

## Required interfaces

None. Blad operates as an independent, self-contained terminal rendering library without cross-component service dependencies.

## Data and schemas

See the Rust API reference for library data shapes.

## Behavioral guarantees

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
   - Structured tool payloads use syntax-highlighted YAML in human output.
   - Stdout uses the application output projection; stderr uses log syntax.
   - Code edits and patches MUST be displayed with unified diff syntax highlighting.
   - For all Kvist MCP tool operations (`kvist.*`, `sovra.*`, `forma.*`), the viewer MUST display a header containing the exact deterministic CLI equivalent command.
4. **Document highlighting:**
   Blad classifies and styles documents using `syntect` with the following precedence: explicit `--input-format` > explicit `--syntax` flag > file extension > shebang line > content checks (diff/log/Markdown markers) > plain text fallback. An explicit `--input-format` selection is trusted verbatim — no detection runs — and an unknown format is rejected with an actionable diagnostic instead of guessing. An unrecognized `--syntax` tag renders plain text.
5. **YAML prose:** Repeat `--yaml-markdown FIELD` to enable Markdown for string
   values and direct string list items of those fields in YAML documents or
   `yaml+markdown` fences. Hosts select the same fields through render options.
   YAML frontmatter never opts in. `--yaml-markdown-multiline` is an
   additional, independent heuristic: it renders any multi-line string as
   Markdown, independent of field name, because a multi-line scalar is not
   always prose and the flag is a presentation choice for output whose long
   values are known to be prose. Without either opt-in, multiline strings
   stay literal. This is a read-only terminal projection, not a YAML
   transformation or export.

## Errors and failure semantics

Malformed documents or unrecognized syntax tags fall back gracefully to unstyled plain text without aborting or corrupting the terminal buffer. An unrecognized `--input-format` tag is the deliberate exception: it is rejected with an actionable diagnostic before any input is read, because a trusted format must never be silently reinterpreted. File I/O errors are reported as structured `std::io::Error` values.

The opt-in YAML prose projection requires a valid single YAML document.
Malformed or multi-document YAML in that mode produces a rendering error.

Standalone configuration merges valid system and user files in that order. A malformed configuration file, including a file containing unknown `[ui]` keys, or a layer that cannot be read as a bounded regular file is ignored in full. Blad emits one stderr diagnostic naming the file and the reason. Other valid layers still apply, and diagnostics do not alter rendered stdout. A missing configuration file is silent.

If Blad attempts to use a configured theme that is missing, unreadable, or invalid (including invalid palette values), it emits one actionable stderr warning and renders with the remaining valid settings. A valid CLI override does not warn about a configured theme it supersedes. Invalid explicit `--theme` or `--theme-file` requests fail.

## Security and authority

Blad operates strictly with read-only authority. Standalone execution never writes to disk or mutates workspace files. It never opens network connections or evaluates remote code.

## Compatibility and verification

Contract conformance is verified through automated polyglot test suites, copy-paste cleanliness tests asserting the absence of scrollbar characters, library embedding tests with external viewports, and unified configuration merging tests.
