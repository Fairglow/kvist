<!-- kvist-design-version: 1 -->

# Blad Design

The design explains how Blad satisfies its approved requirements and contract.

## Design overview

Blad realizes a universal terminal viewer, streaming pager, and tool execution inspector across Markdown, source code, unified diffs, structured logs, and plain text. It embeds into Krona via `blad.library/v1`. It guarantees copy-paste cleanliness by omitting vertical scrollbars and reporting viewport position in the status line.

## Internal structure

- `src/display.rs`: Terminal layout, line metrics, sub-viewport calculations, and status line location formatting.
- `src/markdown.rs`: CommonMark parsing, table formatting, strikethrough, and Mermaid spatial text diagrams.
- `src/syntax.rs`: Syntect engine integration for polyglot source code, unified diffs, and structured logs.
- `src/viewer.rs`: Interactive event loop, search state, scrolling controller, and the public `DocumentViewer` API.

## Interactions and state

When embedded in Krona, the host application owns the Ratatui event loop and allocates sub-viewports to `DocumentViewer`. `DocumentViewer` renders styled text and ANSI spans directly to the provided buffer without spawning subprocesses or PTYs.

Host-owned sources share file detection over an optional name and the
supplied bytes. The viewer receives resolved syntax and palette settings;
it does not consult the host path or independently resolve configuration.

## Algorithms and decisions

The application-output adapter classifies complete payloads before rendering,
not at arbitrary stream chunk boundaries. It serializes structured values to
YAML and uses the existing YAML prose projection. Application Markdown can
also contain explicitly fenced JSON; convert those parsed blocks without
changing surrounding prose. Markdown fields reuse the normal Markdown
renderer and Mermaid support. Explicit diagnostics use Blad's log syntax
and plain rendering on redirected stderr. Embedded log blocks wrap styled
rows to the available width without interpreting Markdown. Preformatted
usage and interactive prompts use literal text. The existing file detector
and viewer remain separate from host output classification.

- **Syntax detection:** Precedence is explicit `--input-format` > explicit `--syntax` flag > file extension match (`find_syntax_by_extension`) > shebang line (`find_syntax_by_first_line`) > content checks (diff/log/Markdown markers) > plain text fallback. An `--input-format` selection resolves once, up front, through `blad::InputFormat::parse`; rendering then trusts the resolved classification verbatim with no path, extension, shebang or content inspection, and an unknown tag is rejected with an actionable diagnostic instead of being guessed.
- **YAML prose:** Parse opted-in single documents with the workspace YAML
  serializer. Highlight the structure and render each selected scalar
  independently into its indented slot. Disable YAML prose recursion inside
  each scalar and do not register scalar links with document navigation.
  Selection is by named field and/or the opt-in multi-line heuristic; the
  structural (literal) pass never applies prose selection. Default rendering
  and ordinary YAML fences/frontmatter stay literal.
- **Clean terminal selection:** The right edge omits vertical scrollbars, terminating in whitespace so mouse drags capture clean code.
- **Window location indicator:** Viewing position is formatted as `[ <percentage>%] L<start>-<end>/<total> <STATUS>`.

## Failure and recovery

I/O errors, parser warnings, or encoding issues emit non-fatal diagnostic notices in the status line. Malformed files render as unstyled plain text rather than aborting.

The standalone configuration loader reads and parses each layer before merging it. Distinguish an absent file from other read failures. Keep per-file read and parse diagnostics separate from the merged settings so the CLI can report them once on stderr without affecting rendering or explicit theme validation.

Resolve the built-in appearance independently of the custom palette. Load only
applicable named themes, trying a named `[ui].theme` before `[ui].custom_theme`.
Parse and validate a theme before applying its appearance or palette. If
configured candidates fail, collect their lookup and validation errors into a
single line; never apply part of an invalid theme. Explicit theme requests use
the same validation but bypass configured fallback.

## Security and resource design

Blad enforces memory limits: documents are memory-mapped or streamed in bounded chunks to avoid allocation spikes on large files. Standalone execution never touches disk outside `$XDG_CACHE_HOME/kvist/syntax_cache/`.

## Verification strategy

Unit tests verify CommonMark rendering and line wrapping. Integration tests verify PTY rendering, search matching, copy-paste whitespace cleanliness, and library sub-viewport buffer rendering.
