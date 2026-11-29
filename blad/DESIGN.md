<!-- kvist-design-version: 1 -->

# Blad Design

Blad is an interactive Markdown file viewer and bounded live stdin pager with syntax highlighting,
search/navigation, tabs, and optional external editing. The opt-in `sessions`
feature reads skott's structured format from `.skott/runs/`, adding session
listing, snapshot output, and transcript export, without live following.

## Design overview

### Bounded Markdown subset intent (2026-11-10)

This user-directed intent bundle defines the six approved 2026-10-27 workstreams
before tests or code: extended autolinks, table inline-code/link colors,
bounded HTML text preservation, definition lists, footnote navigation, and
TOML frontmatter. It preserves text-only, offline, read-only, finite-input and
no-browser defaults. It excludes full CommonMark/GFM conformance, browser
engines, CSS/JavaScript, executable MDX/JSX, templates, image protocols,
merged HTML cells, full TeX/Mermaid compatibility, and other ecosystem
dialects.

Extended autolinks are recognized only outside code, HTML, math, and existing
links. Bare `www.` URLs become `https://` destinations; `http://` and
`https://` URLs keep their schemes; email autolinks remain CommonMark. Labels
are the bare source text, and navigation uses the existing renderer-owned link
metadata. Provisional live-stdin snapshots may revise autolinks when later
input completes or invalidates a URL.

Table inline-code spans use the code-background palette where styling permits,
without atomic spans, nonbreaking whitespace, or geometry changes. Table link
labels use the link palette color and compose with emphasis, header reversal,
row backgrounds, and quote styling. Plain output suppresses both without
changing text or geometry.

Bounded HTML text preservation remains the existing inert HTML projection:
details/summary expand, p/div/br/hr produce text boundaries, common inline
markup applies styles, unsupported markup stays literal or is stripped by the
explicit option, and no attributes, scripts, resources, or navigation are
interpreted. The linear scanner and 64-level style bound remain unchanged.

Definition lists use a term paragraph followed by `:`-prefixed definition
paragraphs. Terms render as bold text and definitions as indented text blocks.
No nested definition lists, images, executable content, or implicit headings/
anchors are introduced. Streaming may revise provisional term/definition
blocks as later input arrives.

Footnote references are inline navigation links to definitions, and footnote
definitions expose backreference links to their references. Selecting a
reference jumps to its definition; selecting a backreference returns to the
first corresponding reference. Missing destinations follow the existing
missing-destination policy. Footnote prose styling remains R-043.

TOML frontmatter uses `+++` delimiters and is displayed as literal TOML in the
existing code-panel presentation. It is not parsed, validated, executed, or
interpreted as configuration. Unclosed TOML candidates remain Markdown until a
closer arrives. YAML frontmatter keeps its existing `---`/`...` semantics.

This intent change uses a deliberate local advisory-review exception while
exact-bundle receipt enforcement is unavailable. No advisory review receipt,
component acceptance, or compliance certification is claimed; independent
source-only observation and a separate source-blind comparison may follow
implementation.

### HTML and inherited-descriptor fixes (2026-10-29)

This user-directed increment uses a deliberate advisory exception while receipt
enforcement is unavailable; no review receipt or acceptance is claimed. It
implements R-077/R-078, not the entire earlier useful-subset backlog.

Add a private linear HTML scanner shared by rendering and inline-label
extraction. Scan only parser HTML payloads, respecting quoted `>` characters,
comments and raw script/style/textarea text across parser chunks. Emit literal
text, bounded style transitions, block boundaries, breaks and rules; retain
source for unsupported/malformed tokens unless explicit stripping applies.
Decode the documented entity subset only in text, then pass it through the
existing inert-text boundary. Keep HTML style state separate from Markdown
style counters so unmatched HTML cannot cancel Markdown emphasis. Bound the
style stack at 64; do not recursively parse HTML or execute attributes.
HTML blocks finish pending inline output; block boundaries break only nonempty
lines, while explicit br preserves empty lines. Tables use the same projection
and span machinery. Preserve raw block text rather than inventing Markdown
semantics within CommonMark HTML blocks.

Recognize only exact initial /dev/fd/N and /proc/self/fd/N spellings with
nonnegative decimal descriptor numbers fitting RawFd. Duplicate with
F_DUPFD_CLOEXEC, not canonicalize/open on proc magic links. Two narrowly scoped
unsafe operations are necessary to receive an arbitrary raw inherited number:
fcntl takes only integer arguments and validates invalid/closed numbers in the
kernel; File::from_raw_fd takes exclusive ownership only after a nonnegative
successful result. No borrowed descriptor is constructed from an unchecked
number. No crate-level guard is relaxed. Use safe Rustix access-mode checks
and opened-descriptor metadata thereafter; do not mutate shared status flags. Read with
the existing bounded reader (readiness wait for inherited nonblocking streams),
then validate UTF-8. Reject character/block devices, directories and unsupported
socket descriptors before reading. Preserve ordinary file/theme/link policy.
Keep descriptor identity separate from the optional reload/edit path and stdin
identity. Snapshot tabs have labels but no file path; stdin alone owns live
ingestion. Relative links therefore resolve from cwd. Do not retain descriptor
duplicates after snapshot completion or supervise/kill producers.

Write fail-first library/CLI/PTY regressions before production code. Follow
with independent source-only implementation observations and a separate
source-blind comparison; neither is acceptance or compliance certification.

Blad is an interactive terminal Markdown viewer with search, navigation, tabs,
and optional external editing. It uses crossterm for terminal interaction and
pulldown-cmark for parsing.

### Search feedback and safe results mode (2026-10-27)

Retain the existing search editing flag and nonempty-query state: editing is
`FIND`, a nonempty confirmed query is `SEARCH`, and neither is normal viewing.
Centralize their active-state predicate. Empty confirmation is normal viewing;
nonempty no-match/invalid-regex searches still have a dismissible results phase.
The footer must change on confirmation and put exit hints before query/error
text so long input cannot hide the basic escape route. Preserve existing
error-status precedence and global help/quit handling.

In the normal-key branch, intercept Esc/lowercase q when search is active to
reset only search. Prompt q remains literal input. Intercept Enter with an
active confirmed query as next-occurrence navigation, including a no-op on
zero results, before the document-link Enter path. Preserve Tab/spatial/heading
exits, Q/Ctrl+Q outside prompts, global Ctrl+C, tab switching and paused stdin.

Do not add palette fields or duplicate rendering: use the existing search
color for underlined passive matches with explicit reverse-off, and the
existing reversed/underlined selection style for the current occurrence.
On resize, retain the previous occurrence index across recomputation, clamping
to the new list; ordinary source updates keep the existing near-viewport policy.
Before reflow, record whether the current span intersects the old content
viewport. Reveal its refreshed span only in that case, preserving a deliberate
manual scroll away. The next-occurrence branch explicitly pauses following so
Enter cannot be undone by the live stream's bottom pin after `G` resumes it.
Carry passive search spans and active search/link spans separately in a frame.
The compositor keeps their ranges separate and grants active ranges priority.
Generalize terminal-line clipping to two ordered overlays while retaining the
single-overlay helper. Track source SGR independently, restoring it whenever
overlay identity changes and reapplying the current overlay after source
style controls, including inside a grapheme. Never paint gutters or split
graphemes. Frame comparison must repaint both the old and new current spans.

Write fail-first PTY regressions for phase feedback, safe q/Esc, errors, empty
confirmation, Enter navigation, explicit quit/help precedence and current-match
attributes across source resets and refresh. Add direct clipping/painting checks
for overlay priority and independently restored source styles. Existing tests
must deliberately assert the revised passive/current projection, not weaken
span or geometry coverage.

This user-directed interaction change uses a deliberate local advisory-review
exception while exact-bundle receipts/enforcement are unavailable. Independent
source-only observation and a separate source-blind comparison follow; no
component acceptance or compliance certification is implied.

### General YAML frontmatter (2026-10-27)

Use one private source-prefix/event adapter for the renderer, link extraction
and heading-anchor discovery. Detect only a first-line opener (after an optional
BOM), scan complete lines for an unindented closer, and leave the source
untouched when none exists. Trim only trailing horizontal delimiter whitespace
and CRLF line endings for recognition, never authored YAML contents. An empty
header and blank first metadata line are valid display inputs. A closer at EOF
is valid without its newline.

Do not globally enable pulldown-cmark's YAML metadata option: the locked parser
also recognizes later blocks and rejects empty/initially blank metadata. Instead
project the detected full prefix, excluding the BOM but including both
delimiters, as synthetic fenced-`yaml` start/text/end events. Parse the remainder
with the existing Markdown options and shift all event ranges by the consumed
prefix length. This reuses the established code highlighter/panel, literal-code
handling and navigation exclusion without duplicating YAML logic or rendering.
Reference resolution consequently never sees definitions inside metadata.
Scripts/math/HTML/Markdown constructs in the prefix remain literal.

Keep detection stateless and linear, without YAML deserialization, alias
expansion, new dependencies or persistent caches. Live stdin continues to
re-render whole provisional snapshots; an unclosed candidate stays Markdown
until its closer arrives, including across chunk boundaries. Test exact panel
equivalence against a fenced YAML block, effective token colors and policy
geometry, malformed/empty input, offsets, ordinary separators, inert controls,
writer/cancellation failures and real PTY search/overflow/resize/streaming.

This user-directed increment uses a deliberate local advisory-review exception
while exact-bundle receipts/enforcement are unavailable. No receipt, component
acceptance or compliance certification is claimed. Independent source-only
observation and a separate source-blind comparison follow implementation.

### Footnote prose style retention (2026-10-27)

Track whether the parser is inside a footnote definition. Resolve the muted
footnote prose color in the same typed `Style` value as emphasis, inline-code
reversal and source-owned links, rather than emitting a one-time raw SGR before
the definition body. Preserve existing heading, quote, link and math color
precedence; footnote prose is the fallback before terminal-default prose.
Flush pending inline content before entering or leaving the definition, and
clear footnote state only after its final content has been emitted. Leave
block-code/table presentation, geometry and definition-tag semantics unchanged.

Every emitted word or wrapped word fragment then reestablishes its own style,
so both finite output and independently clipped/painted viewer rows retain the
theme after resets. Tests must inspect effective SGR state, not just the presence
of a muted escape somewhere in the document. Cover word and grapheme wrapping,
hard/soft breaks, multiple paragraphs/definitions, inline links and bare URLs,
emphasis combinations, code, math, scripts, following prose, palette/color/plain
policies, and viewer reflow with source-owned link/search overlays.

Advisory intent-review exception: this user-requested rendering correction
uses the existing R-043 theming intent with the explicit clarifications above.
No advisory receipt or component acceptance is claimed; the planned exact-bundle
review gate is not implemented.

### First inline table styling subset (2026-10-25)

Generalize the existing table-link token projection into one private
`table_spans` module for source-bound links and emphasis, not a second wrapping
engine. Retain plain cell strings for the solver. Store typed byte spans with
only existing `Style` bold/italic/strike flags and optional navigation identity;
discard colors, reverse and other attributes at this boundary. Merge adjacent
equal spans. Capture projected/inert text offsets, never original Markdown
delimiter offsets.

Map spans through the same whole-word source correspondence used for links.
Each wrapped span carries UTF-8 byte ranges for emitting text and grapheme-aware
display columns for link marks. Map normalized inter-word spaces to the first
source whitespace they replace; omit whitespace lost to wrapping. Explicit
breaks reset output positions. Register links after leading alignment padding
and before emitting styled text, retaining quote/gutter ownership.

Emit only selective SGR on/off pairs for bold (1/22), italic (3/23) and strike
(9/29), so header reversal and row/quote backgrounds survive without full
resets. Disable attributes before padding/separators; the existing output
encoder suppresses them for plain output. Keep all authored text inert and
all writes fallible. Do not change width solving, token boundaries, script/math
projection, dedicated code styling, code whitespace/atomicity or link colors.

Fail-first tests inspect effective attributes through an ANSI parser, including
nesting, adjacent event-split words, styled spaces, Unicode and breaks. Retain
alignment and source-owned links; exercise styled link search/selection,
numbered clipping and resize through the PTY model. Record independent
source-only observations and a separate source-blind comparison after
implementation. This user-directed bundle uses a deliberate advisory exception
while receipt enforcement is unavailable, not a fabricated receipt or acceptance.

### Markdown table delimiter alignment (2026-10-25)

Retain the parser's per-column `Alignment` vector for the current table and
pass it to the output stage, not the integer solver. Each table replaces that
vector, so alignment cannot leak into a later table. After wrapping each cell,
measure each rendered fragment with `unicode-width` and split its spare
column width into leading/trailing spaces. None/left has no leading padding;
right uses all spare space; center uses floor(spare / 2) before the text and
the remainder after it. Empty fragments remain full-width blanks.

Write leading padding before recording the existing wrapped link marks, then
write the fragment and trailing padding. The render writer consequently adds
the correct current display column and quote prefix; viewport composition
continues to own line-number gutters and horizontal clipping. Keep the
whole-word solver, row backgrounds and source-bound link identity unchanged.
Do not inject ANSI into measured cell strings.

Fail-first rendering tests cover exact alignment, Unicode, odd padding, breaks,
empty cells, table-local state and geometry across widths/output policies.
Source-bound navigation and PTY tests cover wrapped/quoted/numbered labels,
selection, padding hitboxes and resize. At the alignment increment, inline
emphasis and code remained flattened; the subsequent emphasis subset above
supersedes that limitation only for its three attributes. This user-directed
bundle uses a deliberate advisory exception
while review-receipt enforcement is unavailable. Independent source-only
observation and separate source-blind comparison follow implementation and do
not constitute human acceptance.

### Automatic bounded stdin pager (2026-10-25)

The user explicitly approves replacing both-TTY routing with automatic paging
when stdout is a terminal. `--dump` already expresses noninteractive plain
output, so do not add redundant pager flags. Keep nonterminal stdout and dump
routes finite, fully validated snapshots. Require `/dev/tty` before entering a
redirected-stdin viewer so Crossterm cannot fall back to reading the document
pipe as keyboard input. Named files validate before terminal entry; defer the
single stdin slot only for the interactive route. Mixed inputs retain order
and canonical/stdin deduplication.

Use one private live-input owner with bounded source, a small UTF-8 carry,
revision and terminal state (live, EOF, stopped or failed). Reuse the locked
Rustix dependency as a default safe readiness/read adapter, without changing
stdin's shared descriptor flags or introducing unsafe code. The event loop
polls readiness and reads bounded batches, checking terminal events between
batches. It never performs an unconditional blocking stdin read or starts a
worker that might be stranded on an idle producer. Exclusive stdin reading is
an invariant of the viewer; kernel/filesystem stalls are not isolated.

Independent source observation exposed editor stdin inheritance and an
abandoned fd-0 reader after closing the stdin tab. Give the live adapter an
owned close-on-exec duplicate of the document descriptor and atomically replace
fd 0 with the controlling terminal through safe Rustix stdio APIs. This is an
explicit process-global effect of the interactive helper, not the renderer.
Release the owned document on EOF, failure or tab close. Editor subprocesses
also receive an explicit terminal descriptor. Do not retain another pipe
duplicate for restoration: returning from/closing the viewer abandons input.

The extracted-package debug suite exposed slow draining when a short pump was
followed by an unconditional 50 ms keyboard wait. Check Crossterm's buffered
events first, then poll both keyboard and document readiness within the existing
refresh/watch deadline. Recheck Crossterm after waking, including signal
interrupts for resize. Producer readiness must wake input draining immediately
without increasing the render cadence or adding a worker.

Store retained source in the live-input owner, not duplicate per-tab buffers.
Pump even when another tab/help is active. The stdin document renders from
the complete retained UTF-8 source, using existing Document/navigation/search
and changed-row Painter paths. Coalesce renders at a minimum 50 ms interval,
extending the interval by the previous refresh cost when needed; bound input
work per pump to 256 KiB in 64 KiB reads and never wait for producer silence.
Keep at most three incomplete UTF-8 bytes between reads. Read no more than the
remaining source allowance plus one probe; terminal input failures stop
reading, retain valid content and are returned after terminal restoration
when the operator closes the viewer. Errors remain in stream chrome even when
ordinary notices are cleared. At EOF flush the decoder and leave browsing
open. Closing stdin stops reading without draining or killing upstream.

Keep a per-tab following bit with the existing numeric positions. Only stdin
uses it: initially pin bottom, pause for upward navigation/search/link/heading
browsing, resume on explicit bottom or downward arrival at bottom. Resize and
activation reapply the bit. Retain source across provisional parses so late
definitions can change earlier output; do not treat blank lines as immutable
Markdown boundaries. Update search and navigation on successful refresh.
Named-file save reload remains debounced and position-retaining, not following.
The library renderer and optional session snapshots keep their boundaries.

Write fail-first PTY tests using a controlling terminal separate from a real
stdin pipe, plus decoder/pump/refresh unit tests and finite-route regressions.
Measure a representative sustained-input workload and document the results
as characterization, not a hard deadline or aggregate-memory guarantee.
This user-directed bundle uses a deliberate advisory exception while receipt
enforcement is unavailable. Independent source-only observation and a separate
source-blind comparison follow implementation; neither constitutes acceptance.

### Simplified viewer keybindings (2026-10-25)

PTY file-follow and back assertions wait for a complete synchronized frame,
not an optional idle poll. A stopped-child regression delays both actions
beyond that poll interval and joins the resumer before cleanup, while retaining
the existing frame deadline and exact destination/title assertions.

The user's README changes supersede the earlier backward-search, `p`, `f`
link-mode and explicit-reload key decisions. Route normal-mode `?` to the
existing help overlay with h/F1; `/` opens only forward search and N/< retain
reverse occurrence traversal. Normal-mode Ctrl+R starts a fresh forward search
with its regex flag enabled; Ctrl+R still toggles that flag inside a prompt.
Delete the private link-mode state and dispatch branch; direct link selection
remains modeless. Remove manual reload requests and their success notices,
leaving the existing watcher-driven candidate transaction, descriptor checks,
failure recovery and search/viewport refresh intact. Migrate manual-reload
PTY coverage to save-triggered frames, pin removed keys as no-ops and verify
Ctrl+R starts regex search without a preceding slash.
This user-directed bundle has an explicit advisory exception while review
receipt enforcement is unavailable. Historical sections below describe prior
increments, not additional current bindings.

### Extracted-package PTY synchronization (2026-10-25)

Actions expected to redraw must wait for a complete synchronized frame within
the existing five-second deadline, not treat a 100 ms idle poll as completion.
Keep the optional-update helper for no-op keys and process-exit tests. Exercise
delayed input processing by briefly stopping and resuming the viewer in a PTY
regression; join the scoped resumer before the owned child can be cleaned up,
including on assertion failure. Theme checks await each tab switch separately so
both intermediate and final documents are observed, including after editing.
This is test-harness repair under R-063, not a runtime timing guarantee or
changed consumer behavior. The user-directed bundle uses an explicit advisory
exception while receipt enforcement is unavailable.

### Release-readiness follow-up (2026-10-25)

Restore the existing contracted backward-search `?` and reverse-occurrence `p`
bindings; keep F1/h for help. Pin them in a PTY before repair and document actual
Home/End, Ctrl+Home/End and modal quit precedence. Reconcile documentation of
explicit export/log writes and nonblank session kinds, retaining historical
findings rather than claiming human acceptance of those clarifications.
The independent source observer also identified stale matches when toggling an
already-entered regex query. A failing PTY regression pins recomputation on
both literal-to-regex and regex-to-literal transitions before the dispatch fix.

Replace diagnostic writer lazy reopening/mutex caching with one retained File
and a borrowed MakeWriter. Opening logging must not wait on FIFOs or report
errors through tracing before initialization (or recursively inside MakeWriter).
Use append/create, NONBLOCK/NOFOLLOW, mode 0600 for new files and descriptor
regularity validation. Report escaped initialization failures directly to
stderr, then keep stderr as the destination. No new thread, dependency or
filesystem discovery. Extend the actual extracted-package verifier with stdin
and pipeline smoke behavior. Use the existing deliberate advisory exception;
independent observation/comparison are evidence, not release acceptance.

### Unix pipeline behavior (2026-10-25)

Resolve empty invocation after argument parsing: terminal stdin shows usage;
redirected stdin becomes one `-` input, except when a session command is selected.
Move initial tab loading into private `viewer_files.rs`, retaining canonical
file deduplication and pre-output validation while admitting a single pathless
stdin document in argument order. Reuse the limited reader with its extra
probe byte, then decode UTF-8. Do not read unused redirected stdin or attempt
terminal reads for explicit `-`. Keep the existing both-TTY viewer gate.

Resolve CLI plain output for noninteractive snapshots unless `--color always`
explicitly requests styles; `--dump` overrides everything. Suppress only
`BrokenPipe` at the process reporting boundary, including final stdout flush.
Replace optional session status `println!` writes with fallible writes so
closed pipes cannot panic. Library writer errors remain errors. Snapshot
reads still require producer EOF and have no hard I/O deadline.
This user-directed bundle has a deliberate advisory exception while receipts
are unavailable; source-only observation and source-blind comparison follow.

### Seamless file reload (2026-10-25)

Use the existing event loop with `event::poll`, not a worker or a new watcher
dependency. A private `viewer_reload.rs` polls no-follow metadata at 250 ms
intervals and waits for an unchanged observation for at least another 250 ms.
Track device/inode, size, mode and nanosecond mtime/ctime, including explicit
inspection errors, so same-length writes, rename saves and recovery are visible.
Remember attempted observations to avoid repeated failure notices. Initialize
each activated tab with a content check so inactive changes are picked up.
Check deadlines even under continuous input. Do not read unchanged contents
every tick or render when a checked source is identical.

Explicit and automatic reload use one candidate read/render transaction and
one metadata/search refresh path. Preserve search editing state and x/y,
clear stale link mode/selection and clamp after success. Automatic success
clears a prior reload error but does not overwrite unrelated notices or search
feedback. Keep the painter and terminal alive. Poll only the active file;
inactive tabs refresh on activation. All existing descriptor and source bounds
apply. Metadata stability reduces partial-save flicker but cannot prove a
snapshot or eliminate synchronous filesystem/render latency. This requested
increment uses a deliberate advisory exception while receipts are unavailable;
independent source observation/comparison follow, without acceptance claims.

### Publication preparation (2026-10-24)

Publish only `kvist-blad` from the existing workspace, preserving `blad` binary
and library targets and the downstream dependency alias. Keep Rust 1.95:
the admitted Merman/Dugong graph requires it too. Package an explicit set of
source, tests/fixtures, README, changelog, unchanged AGPL license and user docs.
Move the architecture-table regression to a local fixture rather than removing
its assertions. Standalone documentation excludes session instructions; the
opt-in Kvist/Skott integration lives in `docs/SESSIONS.md`.

Task-list parser events emit literal `[x] ` or `[ ] ` through the inline
writer using list-marker styling. Plain rendering preserves the same text.
Clarify existing Markdown projection limitations rather than claiming full
conformance. Document current search/help precedence without claiming that
earlier human-arbitration findings have been accepted.

Replace session Option/empty-result failure erasure with `io::Result`.
Use safe rustix descriptor-relative opens for session candidates and
`messages/<filename>`, with NOFOLLOW/NONBLOCK/CLOEXEC and regularity validation.
The direct rustix edge reuses the already locked package, not a new runtime
process or service. Require the session root directory without following its
final link; do not claim isolation of explicitly supplied root ancestors.
Read a maximum 16 MiB plus one byte from each opened regular artifact before
UTF-8/JSON decoding. Deserialize required typed fields while allowing extra
producer metadata, retaining the public manifest value for existing callers.
Listing skips only directories without a manifest, returns empty for a missing
runs root, and otherwise reports errors. Sort a total descending tuple of
optional creation time and ID. Lookup scans all sessions, prefers an exact ID,
and rejects ambiguous/empty prefixes. Load messages before writing snapshot or
export bytes. No error branch returns successful missing content.

Standalone CI covers both feature modes on stable/MSRV, lint/docs, actual
archive extraction, full archive tests and isolated release installs. A
separate explicitly invoked publication surface must bind an accepted clean
revision and version and publish only this package, never the workspace.
Registry/account approval cannot be inferred from a local successful build.

This increment uses a deliberate advisory-review exception while the planned
receipt mechanism is unavailable. The exception is not human acceptance, a
Kvist receipt or compliance evidence. Independent reviews follow implementation.

Blad is a CLI terminal application built on Rust with clap for argument
parsing, crossterm for interactive terminal I/O, pulldown-cmark for Markdown
parsing, and syntect for syntax highlighting. It reads skott session files
and renders them to ANSI-colored terminal output.

## Internal structure

Appearance lives in `theme.rs`: deterministic `RenderOptions` and semantic
`Palette` values are host inputs, not renderer environment policy. CLI policy is
resolved once in `main.rs`; options are forwarded through sessions, viewer
resize and editor re-entry. `output.rs` streams only renderer-owned SGR through
the chosen color encoder. Authored text is made inert both before parsing and
after parser entity decoding; generated and authored controls never share that
trust boundary. Plain output strips every style without changing geometry.
Syntect syntax/theme assets are immutable `OnceLock` values shared across
renders. Editor errors propagate rather than being printed as successful
completion.

The P1 independent audit found entity-decoded controls, unescaped listing
metadata and editor errors discarded by legacy code. Regression tests pinned
the control failures, fixes were applied, and a separate clean-source
observation confirmed the narrowed boundary. Existing search-navigation offset
handling is not expanded by this milestone. Search overlay composition and
editor integration evidence are retained for P5.

P5 originally composed a row-wide search overlay after each content SGR
transition. The production viewer increment replaces it with exact-span
overlays while retaining reset resilience. Terminal text owns
the shared inert-source boundary. Syntax-cache identity is executable evidence,
not a per-render reload. The viewer edit path returns a typed action to an outer
loop; previous viewport documents and terminal guards are dropped before the
editor runs, avoiding recursive viewer frames while retaining all render options.
Editor/status/reread errors continue to propagate.
The final source audit also found that raw Unicode width treated tabs
differently from viewport expansion, causing code-panel padding to manufacture
horizontal overflow. Both highlighting and plain-code paths now use the same
eight-column tab-stop primitive as terminal text. Library and PTY regressions
failed first and then passed; a separate narrow source observer confirmed the
correction. Authored code whitespace is not rewritten.

P5 text characterization (14,900 UTF-8 source bytes, 100 repeated mixed
heading/script/math/code/table sections; optimized test profile): cold render
31.80 ms, warm mean 5.45 ms truecolor, 5.50 ms ANSI256 and 5.36 ms ANSI16.
These are measured corpus timings, not universal latency guarantees. Immutable
asset identity, empty-tool-PATH rendering, unchanged stdin cursor, PTY palette/
projection persistence and whole-output geometry have executable coverage.

```
blad/
├── src/
│   ├── main.rs          # CLI entry point and command dispatch
│   ├── lib.rs           # Library exports
│   ├── session.rs       # Session loading and listing
│   ├── display.rs       # Terminal display and interactive viewer
│   ├── markdown.rs      # Markdown rendering with syntax highlighting
│   └── debug_events.rs  # Debug event logging
├── tests/
│   └── integration.rs   # Integration tests
├── REQUIREMENTS.md
├── CONTRACT.md
├── DESIGN.md
├── IMPL.md
├── TODOS.yaml
└── Cargo.toml
```

## Interactions and state

Blad is stateless; it reads files and displays them without maintaining
persistent state. The interactive viewer maintains transient UI state
(scroll position, search query, match index) only for the duration of the
viewer session.

### Session loading (`session.rs`)

- `list_sessions(log_dir, limit)`: List recent sessions, sorted newest first
- `load_session(log_dir, session_id)`: Load session by ID (exact or prefix match)
- `load_session_by_path(path)`: Load session by directory path
- `load_messages(session)`: Load all messages for a session

### Terminal display (`display.rs`)

- `show_session(session)`: Display current session snapshot (`sessions` only)
- `dump_session(session)`: Output session as plain text
- `view_markdown(content)`: View rendered markdown interactively
- `view_markdown_file(path, content)`: View with edit support
- `dump_markdown(content)`: Output rendered markdown as plain text
- `export_session(session, output)`: Export to combined markdown document
- `interactive_viewer(path, content)`: Full interactive viewer with navigation and search

### Markdown rendering (`markdown.rs`)

- `render_markdown(md, writer)`: Render markdown with syntax highlighting
- `find_syntax(ss, lang)`: Find syntax definition for a language
- `render_mermaid(content)`: Bounded native text-diagram adapter
- `render_table(rows)`: Apply backgrounds and separators to the solved table
- `write_emphasized(...)`: Write text with ANSI emphasis
- `to_ansi_line(ranges)`: Convert syntect highlighting to ANSI

## Algorithms and decisions

The design involves the following key algorithmic and architectural choices.

### Markdown rendering pipeline

Blad uses `pulldown-cmark` for parsing and `syntect` for syntax highlighting.

Supported Markdown features:
- All CommonMark elements
- GitHub Flavored Markdown extensions:
  - Tables
  - Strikethrough
  - Task lists
  - Autolinks
  - Footnotes
  - Superscript/subscript
  - Alert blockquotes ([!NOTE], [!TIP], [!IMPORTANT], [!WARNING], [!CAUTION])
- Fenced code blocks with syntax highlighting (50+ languages)
- Inline and display math (LaTeX)
- Mermaid diagrams (native text-only integration)

### Interactive viewer

The interactive viewer provides:
- Scroll navigation (keyboard and mouse wheel)
- Search with highlight and match navigation
- Status bar showing scroll position and search results
- Scrollbar for visual position feedback
- Edit mode (press `e`) to open file in `$EDITOR`

### Integer table constraint solver

`table/` separates prepared text and wrapping (`cell.rs`), integer optimization
(`mod.rs`), and the existing styled output in `markdown.rs`. Preparation measures
each whole word once with `unicode-width`, after `TerminalLine` normalization.
The same allocation-free wrapped-line iterator serves both height queries and
final string production. Empty explicit lines produce one line.
Table hard-break events and inline `<br>` variants append a cell newline.
Whole-word greedy wrapping has a nonincreasing height as width increases; allowing
width-dependent hard word splits would invalidate that search invariant.
No new dependency or generic continuous constraint engine is needed.

Let `h_rc(w)` be a prepared cell's exact rendered height and `t_rc(w)` its
number of nonempty wrapped text lines (excluding empty explicit lines and
vertical padding). Let `N_rc` be its natural width and `L_rc` its longest
word. Binary-search the smallest integer cell floor `m_rc` in `[L_rc, N_rc]`
such that `w >= 4 t_rc(w)` or `w >= N_rc`. The latter is an explicit
natural-width exemption: no value is expanded solely for shape, even if short
text or many explicit breaks cannot achieve the aspect ratio. For empty text,
both bounds are zero. The predicate is monotone because whole-word wrapping
never gains occupied lines as width grows.

The column bounds are `m_c = max_r m_rc` and `N_c = max_r N_rc`.
They constrain each width independently: `m_c <= w_c <= N_c`.
In particular, there is no table-wide or row-wide aspect floor. All-empty
columns have zero width, and vertical padding is only a rendering concern.

Let `H` be a maximum rendered-row-height cap and
`B = viewport - 3(n-1)` the saturating content budget. For a candidate `H`,
binary-search each column in `[m_c, N_c]` for the smallest width with
`h_rc(w_c) <= H` for every cell. This yields the exact least content width
`S(H)` at that cap. Since `m_c` no longer depends on `H`, `S(H)` is
nonincreasing: binary-search for the smallest cap with `S(H) <= B`.
The cap lies between the maximum explicit-line count and the maximum actual
height at the column floors. Short-circuit infeasible candidates once their
width sum exceeds the budget. If even the floors exceed the budget, return
them directly: no other valid vector can have a smaller total width.
With no viewport or sufficient width, return natural widths directly.
Integer sums saturate at representational limits; proportional products use
`u128`.

Height queries short-circuit on exceeding the cap and allocate no rendered
text. Bounds depend on content, not the numeric viewport width. After cell
preparation, with `T` words/explicit lines, maximum natural width `W` and
maximum floor height `H_max`, the solve costs
`O(T log(W+1) log(H_max+1) + n log n)` including surplus sorting; it does not
enumerate width combinations or height caps.

After solving the cap and floor, distribute surplus up to natural widths by
integer proportional flexibility and largest remainders, with column index as
the stable tie-break. Increasing a width cannot invalidate feasibility.
Minimax height is deliberate: minimizing the sum of row maxima couples the
columns, so simple proportional water-filling does not prove that different
objective. No such global optimum is claimed.

Verification uses brute-force small tables as an independent oracle, plus
rendered-geometry integration regressions and large prepared-text cases.

### Design decisions

1. **Read skott format:** Blad reads skott's structured session format rather
   than defining its own. This avoids duplication and ensures compatibility.
2. **Separate rendering from display:** Markdown rendering is in `markdown.rs`,
   terminal display logic is in `display.rs`. This allows testing rendering
   without a terminal.
3. **Search on rendered content:** Search operates on the rendered ANSI output,
   stripping escape codes before matching.
4. **Mermaid fallback:** Unsupported diagrams retain their source and a visible
   explanation. No renderer invocation launches `mmdc` or other executables.
5. **No state management:** Blad is stateless; it reads files and displays
   them without maintaining persistent state.

## Failure and recovery

The increments below define recovery at the owning viewer boundary, including
the limits of terminal, subprocess and filesystem ownership.

### Bounded file-input increment (2026-10-23)

The next local reliability gap is inconsistent source reading: initial files,
new linked files and editor rereads use unbounded pathname reads, reload only
checks regularity, and theme input is byte-bounded but can wait on a FIFO.
Use one private `file_input.rs` implementation compiled into both library and
binary targets. This keeps the shared reader private while allowing the binary's
theme parser and library's display module to use identical descriptor rules.
No new public API, dependency, worker or shell invocation is needed.

Conservative scope assumption for this user-directed increment: admit standalone
source files up to a fixed inclusive 16 MiB until a separately designed streaming
viewer exists. This is a deliberate new input policy, not an accepted product
baseline or a universal responsiveness claim. Do not add an unbounded override.
Theme input retains its existing inclusive 64 KiB policy.

Open read-only with `O_NONBLOCK | O_NOFOLLOW`, then inspect descriptor metadata.
Reject nonregular objects before reading and reject reported sizes above the
chosen limit before allocating content. Read through `Read::take(limit + 1)`;
check actual byte count before UTF-8 or JSON decoding. Preserve read-error kinds
and report overflow as `FileTooLarge` with the allowed byte count. The extra byte
distinguishes exact-size success from understated/growing input without trusting
metadata as a snapshot. Never render a silently truncated prefix.

Canonicalize explicitly authored initial/link/theme paths before the shared
open to preserve selected symlinks. Reload and editor rereads operate directly
on the already stored canonical path, rejecting a final symlink substituted
since opening. Initial validation precedes output; failed links do not append
tabs/history; reload remains a candidate transaction. Keep the existing editor
failure exit/restoration policy rather than silently changing mode semantics.

Verify exact real document/theme boundaries, a bounded synthetic endless reader,
read-error propagation, nonregular inputs, authored/final-replacement symlinks,
initial no-partial output and usable viewer recovery. Use deadlines/owned-child
cleanup in hang regressions so a defect cannot strand the test suite. Record
scoped implementer inspection, then source-only observation and a separate
source-blind comparison. This bundle uses a deliberate advisory exception while
the planned receipt mechanism is unavailable; no acceptance/receipt is claimed.

The reader is not an ancestor sandbox, snapshot, total-memory bound or hard
I/O deadline. Nonregular objects are opened before validation; device-open
effects and path/open/kernel/FUSE delays remain possible. Per-file bounds do
not bound total tabs or rendered expansion, nor make synchronous rendering,
search or editing cancellable. Session readers and embedded source strings
remain separate boundaries. Preserve the earlier A-01/A-02 arbitration findings.

Scoped implementer inspection: both library and binary use the same private
reader source. Metadata and reads share one descriptor; actual-byte overflow
cannot become a successful prefix, and read errors retain their kinds. Limits
precede UTF-8/JSON parsing. CLI errors keep the existing escaped-stderr boundary;
viewer errors keep the inert footer boundary. Input rejection does not create
tabs/history or commit reload candidates. Editor reread failure occurs after
terminal release, preserving the established failure/exit behavior. No new
dependency, unsafe block, process, thread, network work or write authority is
introduced. Tests reproduce initial/theme FIFO waits and oversized-reload
acceptance before the fix, then cover exact byte/probe counts and recovery.
This scoped inspection is not an independent security certification; kernel,
device, ancestor, aggregate-memory and rendering-latency limits above remain.

### Viewer reliability follow-up (2026-10-23)

Prioritize the observed unbounded launcher wait, explicit reload and the
character-counting PTY evidence gap before larger navigation surfaces.
The five-second timeout is a conservative fixed default: normal launch remains
synchronous, but an owned launcher cannot intentionally keep the viewer waiting
forever. Use monotonic elapsed time after spawn, bounded drain batches and
short sleeps capped by remaining time. Check process completion before the
deadline. On expiry explicitly kill/wait the directly owned child; include
bounded captured output in a typed timeout error. Drop cleanup remains a
fallback for other failures. Do not terminate process groups: a successfully
started browser can legitimately outlive its launcher. No new dependency,
worker, shell invocation or environment-based timeout override is needed.

For reload, read and render a candidate before replacing any live content.
Keep the active content mutable within the document event loop so successful
reload does not release terminal ownership or change tab history. Recompute
owned links/spans and search against the new layout; clear link selection and
clamp x/y at the normal frame boundary. Retain all host rendering options.
Missing paths, invalid UTF-8 and render failures become inert footer errors
while old content/layout/navigation remain usable. `r` in search is literal
input and does not reload; existing modal key precedence is unchanged.
Use Linux `O_NONBLOCK | O_NOFOLLOW` on candidate open and validate the opened
descriptor's metadata before reading. This replaces the first metadata/read
precheck, whose FIFO-replacement race was independently observed. A direct
edge to already locked/vendored `libc` supplies the named flags without unsafe
code or a new registry package; its MIT/Apache-2.0 licensing is unchanged.
Final-component FIFO/symlink replacement cannot redirect the read after
validation. Ancestor-path isolation, concurrent content snapshots, FUSE/device
behavior and giant-file latency remain outside this local viewer guarantee.

Extract the existing terminal guard into a private module without changing its
ownership/restoration semantics to keep the event-loop file below its size
budget. The PTY test screen stores a grapheme at its first display cell and
empty continuation cells. Join subsequent scalars using Unicode segmentation,
including across source SGR transitions, and adjust cursor width using the
same declared Unicode width model. Cursor movement breaks join adjacency;
delayed wrap occurs only for a new grapheme, not a combining extension.
Keep explicit foreground-independent emphasis assertions. This is a bounded
terminal test model, not terminal probing or a claim about all font metrics.

Write regression tests first for timeout and cleanup, retained diagnostics,
reload success/failure/shrink/tab isolation, and wide/combining/joined Unicode
under selection, clicks, clipping and resize. Perform scoped resource/terminal
inspection and separate source-only observation/source-blind comparison.
This user-directed follow-up uses the existing deliberate advisory exception
while review receipts are unavailable; no acceptance or receipt is implied.
Retain the earlier Esc/help interpretation findings for human arbitration.

Scoped implementer inspection: launcher capture and drain batches are bounded,
deadline checks use monotonic time, and explicit timeout cleanup owns only the
direct child. Diagnostics retain the existing inert footer boundary. Reload
validates and reads the same opened descriptor; the initial pathname-check/read
race was corrected after independent observation. No unsafe code, shell,
worker, process-group termination or new registry package is introduced.
Nonregular objects are opened before validation, so this is not isolation
against device-open effects or ancestor-path replacement. Spawn, kill/wait,
regular-file reads and rendering have no hard real-time bound; concurrent
writes are not snapshots. The Unicode harness shares production segmentation
and width libraries and implements only selected terminal controls. This
scoped inspection is not an independent security certification.

### Production viewer increment (2026-10-23)

Keep terminal ownership in the open-file loop rather than each document event
loop. Release only for editor handoff or exit. A retained painter composes
complete, padded rows, compares them to the last successful frame, and emits
changed rows in one buffered synchronized update. Do not clear before writing;
padding erases stale text. Size changes and Ctrl+L invalidate the cache.
Commit cached state only after successful output/flush.

Search stores sorted occurrence spans with rendered row and display-column
intervals. Compile literal queries by regex-escaping them; use the already
vendored Rust regex engine with explicit input/compiled/cache bounds.
Find nonempty matches on normalized plain lines, mapping byte ranges to whole
grapheme display ranges without changing the underlying text. Store direction,
mode and current index; incremental edits choose the closest occurrence at the
viewport. Errors are retained, not treated as empty successful queries.
Span overlays restore accumulated source SGR on every boundary and reassert
the overlay after source resets, preserving syntax outside the exact spans.
Link spans use the same overlay path. Selecting links clears search emphasis.
Spatial navigation compares renderer spans, not label
text; deterministic row/column/source-order ties and horizontal reveal are
shared with search reveal. Source-order traversal remains available.
Table cells retain source-bound byte marks alongside text; the existing
whole-word wrapper maps those marks to final display columns without changing
table geometry. Bare URL occurrences get distinct event-relative identities,
shared by extraction and rendering after script/control projection. Selection
and mouse hit tests no longer guess from duplicate label text.

Closing a tab removes its history entries and decrements higher indexes.
Preserve surviving positions and tab order. Help is a separate transient
rendered document with no link actions; modal cancellation never closes tabs.
Ignore release events and reserve Ctrl-modified keys before plain-character
dispatch, so Ctrl+F does not enter link mode.

Tests precede code: styled exact-span cells, Unicode clipping, multiple
occurrences, search direction/wrap/errors, spatial selection, heading jumps,
closing tabs/history, no full clears or alternate-screen churn, unchanged-row
suppression, resize/stale erasure and terminal cleanup. Scoped input/resource
inspection and independent source-only observation/source-blind comparison
follow implementation. No acceptance or review receipt is fabricated; this
human-requested increment proceeds under a deliberate advisory exception while
the planned review mechanism is unavailable.

Scoped implementer inspection: `regex` reuses the already locked/vendored
MIT/Apache-2.0 engine without adding registry packages, shells or network work.
Queries, compiled automata and DFA caches have explicit limits; matching remains
synchronous and no hard giant-file latency guarantee is claimed. Regex errors
and queries cross the inert footer boundary. Source and bare-link identities
are distinct typed variants, avoiding collisions after length-changing text
projection. Table mark mapping fails explicitly if wrapping loses a token.
All frame rows are clipped/padded, SGR overlays restore source attributes, and
writer/flush/terminal-release errors propagate. PTY evidence checks canonical
mode and echo restoration after exit and editor errors. This scoped inspection
is not an independent security certification or a compliance determination.

### Standalone/session boundary increment

Use an empty default feature set and one `sessions` feature. Compile-gate the
session module, session display helpers, session CLI subcommands/options and
session-specific tests. Keep common flags and positional `Vec<PathBuf>` inputs
in both configurations. Clap version/help need no file/theme I/O.
Session commands live behind a private CLI adapter; `session ID` replaces
`show ID`, while the old non-following `stream` and redundant `view` disappear.
Keep rendering consumers feature-minimal; Kvist's existing all-feature recipes
and CI retain sessions, with an additional no-default-feature CI check.
Remove unused direct runtime dependencies rather than feature-gating them.

Preload canonicalized initial files into the existing open-file vector, dedupe
without changing argument order, and reuse the same event loop for single and
multiple inputs. Keep tab vector order fixed and bracket the selected entry.
Reserve the same marker columns for inactive tabs so labels never shift.
The terminal clips overflow without bringing the active tab to the front.

Capture explicit `xdg-open` diagnostics with a standard-library Unix socket pair:
child stdin is null, stdout/stderr share the capture socket, and the reader is
nonblocking. Drain in bounded per-iteration batches while waiting for the
launcher, retaining at most 4,096 bytes with explicit truncation. Once the
launcher exits, drain only immediately available output; inherited browser
descriptors must not keep the viewer waiting for EOF. No shell or new daemon
is introduced. The later reliability follow-up bounds the synchronous wait.
Successful diagnostics become a retained notice; nonzero status includes the
bounded diagnostics in an error. The viewport inert-text boundary owns display.

Tests precede implementation: both feature sets' help/version/CLI surfaces,
file extension independence, duplicate/multiple-file tabs, stable placement,
active snapshots, and fake launchers producing success warnings, failure,
large/control output and null-stdin reads. Socket-level coverage exercises
bounded reads while a writer remains open. No live browser is required.
This human-approved boundary uses a deliberate advisory exception while the
planned receipt mechanism is unavailable; independent observation/comparison
remain separate from implementation and are not acceptance.

### Viewer polish increment

Use renderer-owned navigation metadata, recorded when inline link spans and
heading prefixes are actually emitted, rather than searching label text (which
confuses duplicates, prose, code and wrapped labels). Preserve metadata on reflow.
The later production increment extends that metadata to table cells and bare
URLs, removing the old text fallback. Share parser options between link
extraction and rendering. Decode UTF-8 percent escapes before path/fragment
resolution; do not invoke a shell.

Keep an indexed open-file list with per-tab viewport offsets and a history of
visited tabs. Render tabs in opening order in the clipped top row, marking
the active tab without reordering. Search/link status and errors belong in the footer.
Navigation failures retain the current document and expose a diagnostic.
Editing hands the complete file to the existing editor after terminal release.

Theme-file loading is explicit, bounded to 65,536 bytes using a limited reader,
strictly deserialized with serde_json, and applied once before CLI dispatch.
Partial palette overrides inherit the resolved base theme. Color depth and
plain-output settings remain independent.

A line-buffering quote writer decorates all quote content (including code,
tables and nested quotes), reasserts background after SGR resets, and pads only
to the available width. The parser reduces inner layout budgets by the border
width. Ordered lists keep one next-item counter per open list.
No new dependencies are required. Test malformed themes, duplicate/wrapped
links, same/cross-file fragments, tabs/back/resize, nested numbering, quote
geometry/spacing and existing showcase styling before production changes.

This increment records a deliberate per-bundle advisory exception while the
planned advisory mechanism is unavailable. This is not a human acceptance,
Kvist receipt or compliance claim.

Scoped audit: theme values are typed colors rather than terminal sequences;
JSON reads are bounded, percent decoding fails explicitly, viewport diagnostics
cross the inert-text boundary and external actions require explicit user input
with separate subprocess arguments. Malformed theme keys exposed a CLI
diagnostic-control gap; theme error output now escapes controls, with failing
root/palette-key inputs covered by regressions. This audit is not an
independent compliance finding.

The separate source-blind comparison found an ambiguity in the heading-slug
contract's punctuation rule. Explicit human arbitration selected preserving
underscores; the contract now lists that exception, matching the existing
documented slug implementation. The original finding and evidence reservations
remain in `IMPL.md`; no automated acceptance is implied.

- I/O errors are reported clearly to the user
- Unsupported math/diagram syntax retains source with diagnostics
- Terminal resize events are handled; content reflows
- Empty or tiny viewports do not panic

## Security and resource design

- Read-only access to session files (no writes without explicit edit mode)
- No network access required
- Paths validated; symlinks not followed when reading session artifacts
- Historical proposal, not an implemented guarantee: "Memory usage proportional
  to document size (streaming for large files)"

The file-input comparison D-01 identified that streaming proposal as inconsistent
with whole-file buffering and the current bounded-input design. It is retained
here as historical, unimplemented intent rather than a capability claim.
Human disposition of the conservative input policy and future streaming
direction remains open; this clarification does not claim acceptance.

## Verification strategy

- Integration tests exercise the full viewer pipeline
- Unit tests for individual rendering functions
- Manual testing of interactive navigation and search
- Compatibility testing with various Markdown dialects and extensions

## Accepted text-only rendering design (2026-10-21)

### P2 script profile

Script spans use literal, unescaped `^` or single `~` delimiters within one
parser text payload. They do not cross whitespace, code, HTML, math or Markdown
formatting boundaries. Native Markdown strikethrough retains precedence.
Surrounding emphasis, heading, link and alert styles are retained. The extension
uses parser source offsets rather than rewriting Markdown, so decoded entity
delimiters and backslash-escaped delimiters cannot acquire script semantics.
Nested script/markup syntax is not interpreted inside a span.
Touching completed spans such as `^2^^3^` are separate projections; empty or
unmatched doubled delimiters stay literal. A decoded entity or escaped token
inside a prospective span breaks its literal source run rather than being
reinterpreted as syntax.

The exact superscript map is digits `0-9`, `+ - = ( )`, `i` and `n`.
The exact subscript map is digits `0-9`, `+ - = ( )`, and
`a e h i j k l m n o p r s t u v x`. Mapping is whole-span: if any character is
unmapped, the complete content becomes `^(content)` or `_(content)`. No glyph
substitution is performed in code, escaped notation, or unmatched delimiters.
This small, stable map is also the script primitive for P3 mathematics.

### P3 mathematical text profile

Enable parser math events and retain their complete source-offset slices,
including dollar delimiters, for source mode and whole-expression fallback.
The private recursive-descent projector accepts literal Unicode, grouped
expressions, one subscript and one superscript per atom, grouped `\frac`
arguments, grouped `\sqrt`, literal `\text`, and matching `\left`/`\right`
parentheses, brackets, escaped braces, bars and angle brackets. Fractions are
always `(numerator)/(denominator)` and roots `√(radicand)`; ordinary groups keep
parentheses, while script groups use the P2 whole-span mapper. Unsupported
commands, duplicate scripts, mismatched groups/delimiters, missing arguments
and executable/macro/include syntax reject the entire projection. There is
no partial conversion, macro expansion, external resource loading or execution.
Fractions also receive whole-expression parentheses when embedded in another
expression or used as a script base: `x/\frac{a}{b}` is `x/((a)/(b))`, not
`x/(a)/(b)`. The P3 independent audit identified this binding case; a failing
regression preceded its correction.

Greek commands cover the conventional lower-case alphabet, common variants,
and conventional upper-case forms. Operator commands cover the documented
arithmetic, comparison, set/logic, arrows, calculus and named-function table in
`docs/USAGE.md`. Escaped TeX punctuation is literal. Small spacing commands
produce a space (negative spacing is omitted); sizing is not graphical.
`\text` permits plain characters, balanced literal braces and escaped
punctuation, not nested commands.

For inline currency conservatism, signed numeric amounts with decimal/thousands
separators remain source. A numeric-leading inline span whose closing dollar
immediately precedes another digit and has no TeX/script/group syntax also
remains source, preserving ambiguous prose such as `$5 and $10`. Explicit
display math is not currency. Escaped/unmatched dollars and code stay literal.

The projector rejects input above 16,384 UTF-8 bytes, structural nesting above
32 and projected output above 65,536 UTF-8 bytes. These are inclusive ceilings.
Resource fallback emits at most 16,384 source bytes at a UTF-8 boundary plus
an explicit omitted-byte count and diagnostic. Other fallback preserves the
original source and delimiters, subject to ordinary table whitespace rules and
inert-control representation. Source mode skips projection entirely.
CRLF is normalized to LF before parsing; standalone carriage returns are
escaped visibly, including decoded entities and code/fallback content.
Inline formulas and fallbacks remain atomic text spans; display formulas are
separate unwrapped blocks. Existing horizontal overflow handles long formulas.

### P4 backend admission

**Historical baseline (Merman 0.10).** P4 admitted Merman with defaults
disabled and only `ascii` plus the flowchart, sequence, state, class and ER
selectors. Merman 0.10 ships a native ER text backend, so no secondary backend
is required; retaining five families justifies Merman's larger graph.
The active graph excludes graphical renderer
crates. Approved `kvist vendor` provisioning updated the canonical locked
snapshot; its documented host acquisition fallback was used when sandbox
toolchain discovery failed. The 0.10 facade (merman + merman-core/ascii/model/
render and transitive graph/ICU crates) replaces the 0.9.x dependency set.
Merman/Dugong are
MIT OR Apache-2.0 with retained translated-source notices; transitive
MPL-2.0, Unicode, BSD and Zlib notices remain distribution obligations.

The adapter rejects rather than pretending success when the scene requires a
non-spatial relation summary. Five-family fixtures admit labelled spatial
diagrams, branches/cycles, groups/control frames, notes, class members and ER
attributes/keys. Tree-shaped families (`treeView`, `mindmap`) are additionally
admitted through a Blad-owned bounded tree projection drawn from the typed
model, so Merman's internal model-evidence framing never reaches the default
output; the remaining `structured_text` families are a staged backlog (gitGraph,
gantt, timeline, journey, kanban, packet, xychart, and the rest). A debug-only
`--mermaid-tree merman` pass-through exposes Merman's raw `structured_text`
projection (internal framing, best-effort, no stability guarantee) for
evaluating that backlog. Browser interactions, directives/front matter,
accessibility declarations, rich HTML, endpoint-product shorthand and
unsupported model features are gated explicitly. Some composite-state
crossings/cycles, namespace-plus-external-note combinations and relation
topologies remain unsupported. Styling and elaborate shapes are text
approximations. The exact profile is documented in `docs/USAGE.md`.

**Current backend (Merman 0.11).** The upgrade retains the text-only features,
parse-once admission, unrestricted viewport and resource policies. The adapter
requests Strict graph presentation, classifies routing-search and port-capacity
misses as unsupported topologies, and keeps the output guard for class/ER relation
summaries. The upstream router now draws simple composite-state cycles.
Merman's new GitGraph tracks, Gantt timelines and Packet bit grids attach
semantic records to their geometry; use them for debug inspection only.
Keep Blad's existing projection for those families and for trees: even
Merman's label-first mindmap can append records for shaped or identified
nodes. No downstream parsing or stripping of that framing is required.

Enforced rejection ceilings: 65,536 source bytes, 8,192 lexical units, 256
nodes/participants/containers, 512 edges/messages, nesting 32, 32,768 model
items, 262,144 model-text bytes, 262,144 grid/document cells, 2,097,152 output
bytes, 256 bytes per grapheme and 2,000,000 deterministic layout-work units.
Model admission checks run after parsing, not before model allocation.
Each call uses a fresh child control with a 500 ms cooperative deadline;
earlier ancestor deadlines also apply. This is checkpoint cancellation, not
hard preemption or a memory sandbox. Reaching a ceiling is an explicit
resource failure, not a promise that every smaller scene succeeds. Source
fallback is bounded to 65,536 bytes with an explicit omitted-byte count.
Source mode bypasses the engine.

The public `RenderCancellation` wrapper lets hosts retain a clone and cancel
controlled document rendering. It does not expose backend types. Cancellation
and deadlines propagate as `Interrupted`; writer errors preserve their original
kind. Unsupported/invalid/resource engine errors get distinct visible source
fallbacks. Diagram output crosses the inert-text boundary again, since labels
may have been decoded by the engine. Completed rows never viewport-wrap or
rotate; width does not alter canonical diagram geometry.

Admission measurements (optimized test profile, 100 repetitions per family):
flowchart 0.847 ms, sequence 0.234 ms, state 0.782 ms, class 0.243 ms and ER
0.450 ms average; cold flowchart 6.85 ms; corpus process peak RSS 17,944 KiB.
A 16-node chain took 8.07 ms; 64-256-node chains explicitly exhausted work in
76-81 ms. These measured fixtures are not universal latency guarantees.

The human accepted `docs/TEXT_RENDERING_PLAN.md` and requested separate milestone
commits. P0 records intent; P1-P5 cover themes/output, scripts, math, native
diagrams, and integration respectively. No graphical intermediate is allowed.
The renderer remains separate from terminal ownership and CLI policy.

Typed render settings carry appearance/palette, color depth, plain-output mode,
math mode, Mermaid mode and diagram charset. Standalone CLI policy is resolved
once from flags/environment/TTY state. Embedders pass resolved settings.
Automatic theme detection uses side-effect-free environment hints; the unsafe
blocking OSC-query approach is removed rather than moved into the render loop.
Immutable syntax/theme assets use a shared once-initialized store.

The existing styled-text pipeline and display-column viewport are retained.
Only renderer-owned SGR may be emitted, with output encoding responsible for
capability conversion and escape-free plain output. Authored controls are made
inert before they can become styling. Semantic palette roles cover headings,
links, alerts, muted text, math, code/table backgrounds, search and chrome.
Colors must not affect the text or measured width.

Scripts use a shared all-or-nothing character mapping. A parser-aware text
event extension handles adjacent delimiters without touching code, escapes or
strikethrough. Unsupported spans retain explicit notation. Math uses the same
script mapping and a small bounded grammar; preserve the complete original
source range for fallback, rather than reconstructing its delimiters.
Initial limits are 16 KiB per formula, nesting depth 32 and 64 KiB projected
text. No macro expansion, file inclusion or executable TeX is supported.

The original Mermaid backend admission selected Merman 0.10
using the accepted corpus criteria before integration. Prefer Merman's text-only
feature set because ER is required. One backend only; record actual dependency
availability, licenses, feature graph and corpus measurements before admission.
Initial adapter ceilings are 64 KiB source, 256 nodes/participants, 512
edges/messages, nesting 32, 262,144 grid cells and 2 MiB output. The selected
engine's deterministic work budget and cancellation control must also be set;
numeric backend-specific values are recorded with its evaluation.
Do not admit an unbounded layout algorithm by checking only its final output.

Native Mermaid regressions retain the production 500 ms cooperative wall-clock
deadline. Nextest starts each in a cold process, unlike a shared libtest process;
CPU scheduling and initialization consume that deadline too. Reserve the whole
current test pool for the dedicated `diagrams`/`mermaid_backend` suites, the
Markdown Mermaid regression and adapter budget-test module, and exact mixed
color-geometry, runtime-tool independence, session dump and viewer diagram
regressions. Source-only fixtures in mixed suites and unrelated tests remain
parallel. The previous three-name policy omitted other engine callers and is
superseded.
Keep one canonical tracked policy at `.config/nextest.toml`, nextest's automatic
workspace discovery path. Remove the former tools-directory policy rather than
maintaining copies. Repository recipes and CI use normal discovery; explicit
alternate configurations remain outside this guarantee. Git ignore exceptions
expose only this policy, not other local `.config` contents. Regression checks
cover discovery, ignore rules, entrypoint consistency and unchanged allocation.
Use a persistent standard-library Python policy regression in `tools/`, outside
the standalone crate's packaged tests, and run it in repository CI. Assert the
exact scoped selector, whole-pool allocation and inherited CI behavior; verify
real start/finish ordering and ordinary concurrency through nextest events.
Do not increase deadlines, retry failures or reclassify cancellation as a
resource error to satisfy these tests. This scheduling policy does not reserve
host CPU against another runner or unrelated processes.

This user-requested test-only repair uses a deliberate advisory exception while
receipt enforcement is unavailable. Independent source-only observations and a
separate source-blind comparison follow; neither constitutes acceptance.

Source-mode bypasses conversion. Unsupported/malformed content gets a visible
diagnostic and its unmodified source (except inert control presentation).
Resource limits have distinct diagnostics; oversized source fallback is bounded
and explicitly reports omitted content. Cancellation/writer failures propagate.
Diagram rows stay unwrapped; viewport clipping and horizontal scrolling expose
overflow. Width/charset changes invalidate diagram layout. No persistent cache
is introduced; any measured need for caching requires a bounded in-memory key
including source, width, charset, palette and engine/options identity.

Each new milestone uses implementation with passing white-box tests, independent
public-contract tests, scoped security inspection and independent compliance
evidence.
Finite test evidence does not establish universal compliance or human acceptance.

P0 advisory input was requested in a separate read-only intent context. Its
nonbinding findings are acknowledged: freeze exact script/math/diagram profiles
before their tests/code; source fidelity excludes inert-control escaping and
explicit bounded omission; backend admission requires measured budgets and
provisioned dependencies; asset reuse and absence of render-time effects need
explicit tests. These dispositions are not a Kvist receipt.

The installed `kvist component accept blad` cannot record revisions while the
project is invalid because of an existing Skott queue timestamp inconsistency.
The accepted human scope is retained here; existing revision digests are not
forged or silently replaced. Historical Blad multiline queue contexts use
chomped block scalars so they satisfy the installed queue validator.