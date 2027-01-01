<!-- kvist-design-version: 1 -->

# Skott Design

## Design overview

Skott realizes the Krona interactive conversational workspace, Bark deterministic shell, and headless test runner using an immediate-mode Ratatui event loop on Crossterm.

## Internal structure

- `src/krona/`: Restricted Ratatui workspace with host-owned scheduling.
  `terminal.rs` owns input, composer routing, and frame layout.
- `src/krona/tabs.rs`: Slot allocation (`F1`–`F11`), LRU demotion, and
  embedded Blad viewers.
- `src/krona/mcp.rs` and `navigator.rs`: Private Maerg connection and Sav
  model adapter. The adapter exposes an explicit read-only MCP tool
  allowlist and a separate typed workspace request.
- `src/krona/approval.rs`: Frozen host-only decision and initialization
  capabilities. Arming is local to the focused tab and consumes the
  capability on confirmation, not on model text or tool output.

## Interactions and state

Krona is a restricted Skott mode, separate from the standalone agent
executor. The UI thread owns tabs, the composer and terminal state. A
supervised worker owns query and inference calls; typed responses return to
the host as data. The host renders the transcript and embedded detail views
through Blad and reuses Skott's prompt panel edge, theme and terminal
cursor. A completed turn can request one bounded local UI operation.
Document bodies and exact previews remain on the host. A tool request
never dispatches the apply capability or invokes Bark.

During a submitted turn, the separate command tool passes bounded argv
to the Maerg host, serially. The navigator interprets the request's purpose;
the host enforces the command grammar, path scope, and native validation
rather than evaluating model prose. The broker keeps complete JSON records
in a bounded response alongside diagnostics; it reports omission rather
than passing truncated records to the model. The UI always reports the
observed exit or dispatch disposition. A session-only flag controls whether
the UI also shows the invocation and a YAML projection of the response.
The worker's cancellation token reaches the command supervisor. Interactive
handoffs finish the turn, restore the terminal, and do not expose native
prompt input to the model.

For `Ctrl+B`, the UI loop restores raw mode, alternate screen and bracketed
paste before invoking the embedder's foreground callback. Workspace state
remains in memory. Disarm any preview and retire navigator work before
handing off. On return require a newly verified profile, build a new
terminal renderer and preserve snapshot tabs, without merging Bark output
into chat. Do not hand off while an exact action is being applied.

The profile gate uses a short Sav transport deadline and a synthetic,
tool-free request after profile disclosure. Success permits opening the
composer but does not guarantee future network or provider availability.

The optional bookmark owns one versioned locator under the private
per-user XDG state directory, outside the checkout. Writes use a
same-directory atomic replacement. A digest of the canonical path and
directory identity scopes the slot. Load and save are explicit host
operations, not model tools. Reopening schedules an ordinary scoped read
instead of hydrating a rendered view or restoring background work.

The Ratatui loop handles terminal input. When an in-flight tool executes, the composer remains responsive, allowing the operator to steer or cancel without blocking.

## Algorithms and decisions

The standalone Skott transcript classifies output at complete block boundaries; a JSON
outcome spanning stream fragments is not parsed as separate paragraphs.
Blad projects it to YAML with `reason` opted into Markdown. The retained
source block re-renders on resize, including Mermaid diagrams.
Headless human output uses the same classification, and observers project
bounded journal records without changing the journal. Captured stderr uses
Blad's log syntax, outside the model conversation and saved session.

The About build timestamp formats `SOURCE_DATE_EPOCH` (or the build clock when
unset) in UTC without executing a platform-specific `date` command. An invalid
explicit epoch fails the build instead of substituting a nondeterministic time.

- **Ratatui vs Zellij:** Immediate-mode Ratatui was chosen over external multiplexers to eliminate background daemon requirements and PTY border artifacts.
- **Slot Allocation:** Fixed `F1` for Krona Navigator, direct access `F2`–`F11`, and `F12` for tab manager.

## Failure and recovery

Terminal guards restore screen and input state on normal exit and returned
errors. A crash does not save or replay pending actions. Only explicitly
saved bookmarks survive reopening.

The host prompt adapter constructs typed argv with `--yolo` and `--no-ask-user`
for Copilot, never from provider profile argument templates. It announces that
policy before dispatch. It retains the existing bounds, provider routing
isolation, and single-attempt supervision.

Copilot JSONL and Gemini's final JSON are the only sources of provider
observations. The adapter measures elapsed time on a monotonic clock and uses
the existing progress and tool events. The journal receives numeric metrics
and redacted metadata only; command arguments, tool output, and reasoning
text are not recorded.

## Security and resource design

Only the host command broker may interpret typed argv as an invocation.
Model prose, file contents, and tool results are never evaluated. The trusted panel
consumes a host-owned, one-shot Maerg callback on a focused confirmation
key. It never executes a `cli_invocation` supplied by an assistant.

## Verification strategy

Hosted ACP socket fixtures create sockets in private temporary storage, not
under the source mount. The case that checks socket diagnostics after validating
the root-owned provider runtime runs in the mandatory outer Linux host lane:
inside a user namespace, the host system tree's root UID is not mapped.

Unit tests verify slot algorithms and parser schemas. Conformance tests verify PTY event handling, non-blocking interleaving, and clean terminal selection without vertical scrollbars.
