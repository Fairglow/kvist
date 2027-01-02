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

The navigator stages a typed handoff as its terminal action. The host
joins that invocation before release to Bark. A fresh interpretation
sizes the complete candidate request using Sav's request estimate and the
selected profile's effective window and response reserve. Preserve the
original request and correlated dispositions; try the complete observation
first, then remove optional recent conversation before reducing result data.
Reduce the largest bodies first. For decision catalogs excerpt prose before
omitting a body, leaving option IDs untouched and marking excerpts. Mark any
omitted body explicitly and direct the operator to Bark. Navigator cancellation
is separate from native command cancellation. No native prompt input crosses
into model context.

The navigator's command guidance maps quality checks to `verify` and
explicit mechanical fixes to `verify --fix`, independently of queue state.
It gives the same typed step shape as the handoff tool and directs the
navigator to read structured decision options and to pair a dismissal preview
with its fixed apply step via Maerg's typed binding for explicit dismissal.
The navigator never receives the bound approval. Inference is
bounded by time, cumulative tokens, model context and supplemental reads,
not by a separate conversation-round counter. Exhausting supplemental
reads does not block a terminal handoff. A failed initial turn reports
that no Bark command started; a failed interpretation points to the
already-recorded Bark outcome.

The native host supplies the navigator's read-only tool catalogue from the
same definitions as the private server. A turn opens MCP only on its first
supplemental read. Transport errors discard that connection and report an
unavailable lookup to the navigator, not a failed Bark command. Protocol
control replies and evidence reads have separate deadlines; neither governs
the lifetime of an admitted Bark command.

The controller resolves global keys before the focused view's editor or
search. Keep stable identities separate from slots, preserve drafts and
scroll on focus changes, and use view-owned facts for shared status.
Construct both fixed tabs up front and choose only initial focus. `Ctrl+B`
selects the fixed native Bark view without recreating it; admission does not
change focus. Bark-first entry defers profile selection until Enter on
an inactive Krona tab, using the restored terminal for the existing chooser.
When exclusive terminal ownership
is necessary, restore the terminal and preserve the frame until return.
Use host-owned document sources and one resolved theme for all viewports.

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

Only a completed, nonempty answer inserts a final-result row before its
Markdown rows. The viewport sizes the rule and selects the strongest neutral
foreground for the panel, leaving Blad's explicit Markdown styles intact.
The final-result row also bounds auto-compaction within the current scroll
horizon. Exact repeated streamed text is matched against retained Markdown
source at completion, never against wrapped terminal rows. Nonmatching text
and diagnostic notices remain visible; saved records and clipboard export
omit the divider.

The About build timestamp formats `SOURCE_DATE_EPOCH` (or the build clock when
unset) in UTC without executing a platform-specific `date` command. An invalid
explicit epoch fails the build instead of substituting a nondeterministic time.

- **Ratatui vs Zellij:** Immediate-mode Ratatui was chosen over external multiplexers to eliminate background daemon requirements and PTY border artifacts.
- **Slot Allocation:** Fixed `F1` for Krona and `F2` for Bark; allocate or
  demote only dynamic tabs in `F3`–`F11`. `F12` opens the tab manager.

## Failure and recovery

Terminal guards restore screen and input state on normal exit and returned
errors. Scoped retained conversation and handoff results do not restore
live execution or inference; bookmarks separately preserve locators only.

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
