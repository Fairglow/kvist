# Changelog

## Unreleased

- Upgraded to **Merman 0.14**. Input semantics are pinned to Mermaid 12
  (`CompatibilityPolicy::Mermaid12`) so Blad's resource ceilings stay
  authoritative under Merman 0.13+'s Mermaid 13 defaults. New **`pie`**
  family renders clean spatial percentage bars; Merman 0.13+ also removed
  the record dumps from the `--mermaid-tree merman` debug view.
- New **`--yaml-markdown-multiline`** heuristic extends the opt-in YAML prose
  projection to every multi-line string in YAML documents and `yaml+markdown`
  fences, independent of field name. Single-line values and named fields are
  unaffected, and the default remains literal, so existing dumps and pipelines
  are byte-identical. Hosts select the same heuristic through
  `RenderOptions.yaml_markdown_multiline`; Skott and Kvist enable it by default
  in their human transcript renderers (never in protocol/JSON output).

## 0.4.0 (2026-12-10)

- New **`--input-format <FORMAT>`** trusts an explicit input format instead
  of detecting it: `markdown`, `plain`/`text`, `diff`/`patch`, `log`/`syslog`,
  or any bundled syntect grammar by name, alias or extension. The selection
  resolves up front through the new `blad::InputFormat` and wins over
  `--syntax`, file extensions, shebangs and content checks; an unknown format
  is rejected with an actionable diagnostic before any input is read.
  This is the natural route for streaming input (`cat events.json | blad
  --input-format json`), where a pipe has no filename or recognizable content
  to detect.
- Added the **embeddable `DocumentViewer`** (`blad::DocumentViewer`,
  `ViewerOptions`, `Viewport`, `EventOutcome`): a host-owned Ratatui
  sub-viewport renderer for standalone and embedded documents, with keyboard
  and mouse routing that leaves global host shortcuts to the host.
- Added **standalone XDG configuration** (R-022): read-only, optional
  `$XDG_CONFIG_HOME/kvist/config.toml` and `/etc/kvist/config.toml` layers
  (`[ui] theme`, `custom_theme`, `line_numbers`, `wrap`, `scrollbar`) with
  user-over-system field merging. Each layer loads independently; an
  unreadable or malformed layer is ignored in full with one stderr diagnostic
  naming the path and reason, while valid layers still apply. Absent
  configuration preserves defaults and no invocation writes configuration.
- Added **custom XDG themes** (R-023): `--theme <NAME>` resolves a named
  theme from the user and system theme directories, validated before any
  aspect is applied. An unusable configured theme warns once and preserves
  the remaining valid settings; an invalid explicit request fails.
- Whole-file **source, diff and log highlighting** now shares one selection
  module (`src/syntax.rs`): explicit tag beats file extension beats shebang
  beats content checks, with dedicated diff/log renderers, multiline-construct
  coverage, and trailing-dot filenames treated as extensionless.
- Dropped the viewport **scrollbar** column: rows fill the full frame width
  with a blank rightmost body cell, strengthening clean copy-paste.
- **TOML frontmatter** (`+++` blocks) renders as literal highlighted source,
  mirroring the YAML `---`/`...` header handling.
- Upgraded to **Merman 0.12**. Simple composite-state cycles now render with
  both directed transitions. Routing and port-capacity misses still show the
  original source, with an unsupported-topology diagnostic. Merman 0.12's
  improved edge router also resolves class/ER relations that 0.11 left
  insufficiently routed (for example duplicate inheritance arrows), so those
  diagrams now render faithfully with every arrow and label instead of being
  rejected.
- New **Mermaid families** render in text mode through Merman 0.12's clean
  spatial ASCII projections, which append no backend evidence records:
  `block`/`block-beta` (grouped block diagrams), `agentflow`/`agentflow-beta`
  (agent workflows with typed steps), `usecase-beta` (actors, boundaries and
  use cases), and `swimlane-beta` (swimlanes, parsed to the flowchart model so
  they inherit its admission and projection). Each new family carries the same
  bounded node/edge ceilings as the existing spatial families.
- The **`--mermaid-tree merman`** debug view now exposes native branch
  tracks, Gantt timelines and Packet bit grids. The default view keeps
  Blad's bounded projections for those families without the appended backend
  records.
- Expanded documentation (README, CONTRACT, REQUIREMENTS, DESIGN, USAGE,
  EXAMPLES) to describe the full feature set, including YAML/TOML frontmatter,
  polyglot file examples and the trusted input-format route.

## 0.3.4 (2026-11-13)

- Migrated the Mermaid backend to **Merman 0.10** (facade `Renderer` /
  `parse_semantic` / `artifact.render`; the semantic model and resource types
  moved to the `merman::model` crate). The five spatial families, all budgets,
  the 500 ms cooperative deadline and the four error categories are unchanged.
- Added **`treeView`** and **`mindmap`** through a Blad-owned bounded tree
  projection (4,096 nodes, depth 64) rendered from the typed model, so Merman's
  internal model-evidence framing (`name(bytes=N)="…"`, `[id=.., level=..]`, …)
  never reaches the default output.
- New **`--mermaid-tree text|merman`** flag / `RenderOptions.mermaid_tree`:
  `text` (default) uses Blad's own clean tree; `merman` is a debug pass-through
  of Merman's raw `structured_text` projection (best-effort; that framing is
  Merman-internal, not a stable documented format).
- Relaxed the `structured_text` restriction to **staged support**: the remaining
  structured families (`gitGraph`, `gantt`, `timeline`, `journey`, `kanban`,
  `packet`, `xychart`, and the rest) are rejected in text mode with an
  explanation and can be inspected via `--mermaid-tree merman`. Their internal
  Merman features are enabled for that inspection without adding external crates.
- Documented the new families (USAGE/CONTRACT/DESIGN/EXAMPLES) and added backlog
  tasks for the remaining `structured_text` families.

## 0.3.3 (2026-10-30)

- Preserve unsupported HTML literally by default, with `--strip-html` to remove
  markup without losing text. Render expanded details/summary, block/line
  breaks, rules and common inline styles without executing HTML or attributes.
- Read Bash process substitutions and inherited descriptor paths as bounded
  UTF-8 snapshots, without canonicalizing pipe pseudo-targets or enabling
  device/FIFO reads, editing or automatic reload.
- Upgraded dependencies (`pulldown-cmark` and others).

## 0.3.2 (2026-10-27)

- Render general **YAML frontmatter** as literal source in a searchable
  code panel: prefix-only detection, preserved body navigation, empty headers,
  BOM/CRLF and `---`/`...` closers, and streaming snapshot updates when a header
  closes. No YAML execution, validation or schema enforcement.
- Footnote prose retains its theme across wrapped rows, paragraphs and inline
  links, emphasis, code and math, without leaking into following prose.
- Clarified search modes and current-match highlighting: the current match uses
  reverse video, other matches stay underlined, with FIND/SEARCH footer hints.
- Isolated the native Mermaid regression and deadline test fixtures.
- Upgraded dependencies; unpinned the other workspace components.

## 0.3.1 (2026-10-26)

- **Breaking:** terminal stdout now automatically pages piped/redirected stdin
  live (`cat FILE | blad` or `blad -`), without waiting for EOF. Use `--dump`
  to retain finite noninteractive output; redirected stdout remains finite and
  plain by default. Missing controlling terminals fail with a `--dump` hint.
- Bounded 16 MiB live source, split UTF-8 handling, provisional whole-document
  Markdown, timed/coalesced refresh, follow/pause/resume, retained EOF browsing
  and persistent input failures with nonzero exit after terminal restoration.
  Input continues across tabs/help; quit never drains or kills the producer.
- Quiet success when downstream readers close finite output early.
- Simplified viewer keys: `?` opens help, `N`/`<` move to previous matches,
  links need no mode, and file reload is automatic only. Removed `p`, `f` and
  `F5` actions; normal-mode `Ctrl+R` starts regex search and search-prompt
  `Ctrl+R` still toggles regex.
- Table delimiter left/center/right alignment in headers and wrapped cells,
  with Unicode-aware padding and precise aligned link selection/hitboxes.
- Bold/italic/strikethrough combinations in table cells, preserving wrapping,
  row backgrounds, header reversal and styled link/search positions. Dedicated
  inline-code cell appearance and code-specific wrapping remain deferred.
- Upgraded Merman to 0.9 and other dependencies.

## 0.3.0 (2026-10-25)

First release of the standalone `kvist-blad` crate.

- Package name `kvist-blad`; executable and Rust library remain `blad`.
- Local Markdown viewing, stable tabs, literal/regex search, precise links,
  heading navigation, explicit reload and external editing.
- Debounced automatic file reload with retained viewport/search and recovery
  after failed reads; inactive tabs refresh when revisited.
- Bounded stdin snapshots (`cat FILE | blad` or `blad -`), plain pipeline
  output by default, and quiet success when downstream readers close early.
- Restored documented backward-search/reverse-match bindings and aligned key
  references; diagnostic logging retains one descriptor, rejects blocking or
  linked destinations and reports initialization failures visibly.
- Recompute existing matches immediately when toggling literal/regex search.
- Dark, light and terminal-native palettes; strict JSON palette overrides;
  explicit color policy and escape-free rendered dumps.
- Syntax highlighting, wrapped tables, task completion markers, bounded
  mathematical text and five-family text-only Mermaid diagrams (Merman 0.9.1).
- Self-contained package fixtures, unchanged AGPL license text and standalone
  package/installation verification.
- Separate opt-in Kvist/Skott snapshot/export integration with explicit
  bounded artifact errors and descriptor-relative no-follow message reads.

Supported executable target: Linux; x86_64 is verified. Rust 1.95 or newer.
This is not full CommonMark/GFM/TeX/Mermaid conformance, an unlimited-stream
pager, or a promise of hard resource/latency bounds. See the user guides for
details.
