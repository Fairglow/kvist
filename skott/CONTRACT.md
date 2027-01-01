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
- Multi-tab layout supporting slots `F1` (Navigator conversation) through
  `F11` (Blad documents, inspectors, retained run views) and `F12`
  (`:tabs` or `:pick` tab manager). Owned reproduction sessions are planned.
- `:open` reads approved project workflow documents; `:watch` observes
  retained state without acquiring run ownership. `:cancel` can interrupt
  the current read or model turn, not a Maerg task run.
- Interactive Tab Strip replacing top transcript border.
- Non-blocking composer allowing command interleaving and steering during in-flight tool execution.
- Thinking visibility modes: `auto-compact`, `collapsed`, `expanded`, and `hidden`.
- `:setup [PROFILE]` inspects and discloses a local profile. `:check` tests
  the selected endpoint with a fixed synthetic prompt, without tools or
  project data. `:enable` grants the disclosed native loopback profile
  permission to answer questions for the window; `:disable` revokes it.
  Neither setup nor the check enables chat or changes the saved binding.
- `:init` shows a trusted scaffold preview only outside a project. A
  focused confirmation initializes the displayed empty directory and
  opens a fresh offline workspace; leaving the panel disarms it.
- `:bookmark` saves the focused Blad document or retained-run view, replacing
  the last bookmark for this checkout. `:reopen` explicitly fetches the
  current view. Missing or invalid bookmarks report an error. Neither
  operation saves or restores chat, profile grants, or pending actions.
- `:tools` lists a bounded in-memory history of completed navigator reads.
  `:tool [READ-ID]` opens a read's inputs and result in Blad. Equivalent
  CLI commands are shown only where their effect matches the read.
- `:bark` hands terminal control to the embedder. With a returning shell
  host, the same tabs and local transcript resume; pending approvals,
  inference grants, and queued questions do not. Shell output stays in
  Bark rather than entering the navigator's conversation.
- **Markdown-only output:** every command and tool result is rendered
  as Markdown through Blad — tables and Mermaid diagrams where the
  data supports them. Krona never surfaces raw JSON or YAML: it
  renders the structured value (JSON with Markdown prose fields, or a
  command's rich Markdown rendering) and chooses the rendering that
  best serves the data. The CLI formats are `json` (default), `yaml`
  (lossless conversion of the same value), and `markdown` (alias
  `md`); Krona always uses the Markdown side of that rule.

### 2. Bark CLI and Headless Execution (`skott.cli/v1`)
- Deterministic non-conversational execution with NDJSON event streaming.
- Human answers and outcome reports use Blad, with JSON shown as YAML and
  Markdown rendered in `reason`. Stderr remains diagnostic log content, also
  when it is captured into the transcript. The NDJSON and journal formats
  are unchanged.

### 3. MCP stdio Client Adapter
- [Krona's private wire contract](../docs/krona-mcp.md) is owned by Maerg.
  Skott hands only the allowlisted model-safe tools to Sav and keeps local
  document reads, terminal input, and any action confirmation out of that list.
- The trusted host previews an existing exact Sovra plan through a separate
  local callback. A terminal confirmation consumes that capability once;
  changing tabs, editing the composer, or deferring disarms it. No model tool can prepare or dispatch
  a plan. Other action descriptor types remain planned.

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

- Model tool output cannot trigger a write or execution. Workflow effects
  require the focused terminal-only capability. Bookmark writes are
  explicit per-user UI preferences, not workflow effects.
- Sandboxed task execution is mediated exclusively through Galla.

## Compatibility and verification

Verified through automated contract test suites, PTY integration fixtures, and copy-paste cleanliness checks.
