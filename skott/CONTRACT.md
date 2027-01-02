<!-- kvist-contract-version: 1 -->

# Skott Contract

## Boundary and ownership

- **Component ID:** `kvist.skott`
- **Owner:** Skott interactive workspace engine
- **Consumers:** Human operators, Krona TUI, Bark CLI shell (`kvist shell`), and headless batch runners.

Skott provides the terminal user interface, prompt composer, multi-tab session management, and process supervisor for sandboxed task executions.

## Provided interfaces

See the [Skott Rust API](../target/doc/skott/index.html) for workspace,
headless execution and integration entry points. An interactive embedder can
start a session via `start_session` and consume events without taking over
the provider connection directly. Choose the headless surface when the caller
consumes deterministic batch output instead. Host confirmation remains
separate from model output in either mode.

### 1. Krona Workspace Surface (`skott.krona/v1`)
- `F1` is always Krona and `F2` is always Bark. Both are present and fixed,
  regardless of launch focus. `F3`–`F11` select dynamic tabs, including
  Skott; `F12` opens the tab picker. From a Bark-first launch, Enter in an
  uninitialized Krona tab explicitly enables the agent-readiness check.
- Enter submits free text to the verified native agent. Escape cancels the
  current read or model turn, not a Maerg task run. `Ctrl+Q`, `Ctrl+C`, or
  `Ctrl+D` on an empty composer quits; the agent can also request exit.
- Ask the navigator to open a workflow document, observe retained run
  state, inspect a tool read, or preview an exact decision or an empty
  directory scaffold. Only focused operator confirmation applies a preview;
  leaving the panel disarms it.
- Ask Krona to perform a Kvist operation in free text. The host runs
  public Kvist commands in Bark after the proposing invocation ends.
  This is the primary path for requested operations, including `status`
  and `verify`. Checking format, lint, build, and tests uses `verify`;
  when repairs are requested it uses `verify --fix`, not the
  task queue.
  Ask for a decision's options to get the catalog's advisory alternatives
  without choosing one. Ask to dismiss a specific decision to return its
  task to pending without cancelling or running it, entering a reason, or
  copying an approval. Asking for a dismissal preview does not dismiss it.
  Unavailable supplemental MCP reads do not disable Bark handoffs.
  Observed outcomes return to the same conversation at the declared boundary;
  exact commands and complete structured payloads stay in Bark, and agent details
  stay in Skott. Navigator time, token, and lookup bounds do not limit
  how long admitted Bark commands can run.
- `Ctrl+S` saves the focused Blad document or retained-run view, replacing
  the last bookmark for this checkout. `Ctrl+O` explicitly fetches the
  current view. Missing or invalid bookmarks report an error. Neither
  operation saves or restores chat, profile grants, or pending actions.
- Krona retains a bounded in-memory history of completed navigator reads.
  Inspection opens a read's inputs and result as YAML in Blad. Equivalent
  CLI commands are shown only where their effect matches the read.
- An admitted handoff does not move focus. `Ctrl+B` focuses the
  existing session for direct command
  entry and inspection. Use `F12` for the searchable picker and its
  Open document route, `Ctrl+Tab` or
  `Ctrl+Shift+Tab` to cycle, and `Alt+1` through `Alt+0` for direct slots.
  Switching preserves view state but disarms approval. The shared scope,
  work and input-needed summary is independent of focused content.
- Reopening a matching workspace restores bounded history; it does not
  start a navigator, attach an agent without owner verification, or restore
  authority. A retained Skott document is history rather than a session.
- Captured command output goes to the navigator as JSON, independently of
  verbose mode. Krona preserves complete projected results that fit the
  navigator's context. If the result will not fit, it reports command
  dispositions with explicitly marked excerpts or omissions, not invalid
  partial JSON. Markdown remains for conversational prose and document views.

### 2. Bark CLI and Headless Execution (`skott.cli/v1`)
- Deterministic non-conversational execution with NDJSON event streaming.
- Human answers and outcome reports use Blad, with JSON shown as YAML and
  Markdown rendered in `reason`. Stderr remains diagnostic log content, also
  when it is captured into the transcript. The NDJSON and journal formats
  are unchanged.

### 3. MCP stdio Client Adapter
- [Krona's private wire contract](../docs/krona-mcp.md) is owned by Maerg.
  Skott uses the native host's catalogue to give Sav the allowlisted query
  tools and connects only when the navigator uses a supplemental query.
  Terminal input, action confirmation, and the Bark command broker remain
  separate from MCP.
- The trusted host previews an existing exact Sovra plan through a separate
  local callback. A terminal confirmation consumes that capability once;
  changing tabs, editing the composer, or deferring disarms it. This does
  not let the model confirm a preview or bypass native Maerg approval
  evidence. Other action descriptor types remain planned.

## Required interfaces

- `galla.runner/v1`: Sandboxed process execution and namespace isolation.
- `blad.library/v1`: Embedded polyglot document and tool call viewing.
- `sav.direct_transport/v1`: Brokered LLM model transport and streaming.

## Data and schemas

- `ActionDescriptor` (planned): Schema-validated mutation descriptor emitted by Sovra/Forma.
- `TabDescriptor`: Active tab metadata (`slot`, `kind`, `title`, `activity`, `pinned`).
- Bookmark: Versioned read-only locator; no persisted layout or authority.

## Behavioral guarantees

1. **Non-blocking input:** Composer remains interactive while tools or model reasoning are active.
2. **Copy-paste cleanliness:** Viewports omit vertical scrollbars, reporting window location in status line.
3. **Background inspection:** Changing tabs does not cancel the current
   unprivileged navigator turn or detach a read-only observer. Worker
   lifecycle and provider-wide admission are not part of this release.
4. **Final result:** A completed Skott answer starts at a labeled divider
   and uses high-contrast prose with Blad formatting intact. In `last`,
   thinking and tool activity fold behind placeholders once the answer
   arrives, and a repeated streamed copy of the answer is not shown.
   `show` keeps the corresponding activity expanded. A view already
   scrolled into history keeps its place until the operator returns to
   the live tail. The separator is not part of the saved answer.

### External host prompt sessions

For shared Copilot profiles, `--allow-host-execution` without `--acp` grants
Copilot automatic approval for tools, paths, and URLs. Copilot's trust and
organization policies still apply. This does not change Gemini approvals,
explicit ACP sessions, or Galla execution. A provider permission failure does
not complete a prompt or cause a retry.

Prompt sessions report elapsed time and available usage and activity counts.
Copilot may also show provider reasoning summaries, reported file paths, and
command names. Missing provider usage is not estimated. These observations
are not evidence of native tool execution or effects.

## Errors and failure semantics

- Stale plan digests or drifted targets reject execution without corrupting workspace files.
- Terminal resize events recalculate layout dynamically without dropping session state.

## Security and authority

- Model text and tool results never dispatch commands. Only a typed request
  admitted by the native host for a current request can invoke Kvist after
  the proposing turn ends. Bookmark writes are
  explicit per-user UI preferences, not workflow effects.
- Sandboxed task execution is mediated exclusively through Galla.

## Compatibility and verification

Verified through automated contract test suites, PTY integration fixtures, and copy-paste cleanliness checks.
