# Krona hands off execution to Bark and resumes on results

## Problem

[RFC-0005](../RFC-0005/proposal.md) lets an explicit operator request
delegate work through public Kvist commands. Today, captured commands run
inside the navigator turn and share its time and cancellation budget.
Foreground dispatch can also depend on the model finishing its reply.
Neither should be true for a command that might take milliseconds or days.
The foreground shell handoff also prevents switching freely between the
conversation, the command, and its agent session. Bark exposes some agent
activity in its own output today; hiding that detail must not leave the
operator without useful task progress.

## Decision

Make the navigator a short-lived planner and interpreter, not a command
runner. It proposes an ordered, bounded batch of public Kvist actions and
hands it to the host with a continuation point and a compact context. The
host validates and durably accepts the handoff. The navigator invocation,
its model stream, and its private helpers end **before** the first command
starts. Dispatch then needs no further model reply. No Krona worker, timer,
poller, or waiting model call stays active on behalf of the handoff during
command execution. Native progress can update the workspace without
waking the navigator.

The Maerg-side host owns sequencing, native execution, cancellation, and
recording results. **Bark executes the admitted actions**, using the same
command session and dispatch path as if the operator had entered them
there. The difference is that Krona supplies an ordered, validated command
set instead of the operator typing it. Do not replay keystrokes, pass
generated shell text, or run the commands through a second broker behind
Bark. A Bark-launched agent uses the same native Skott session it would use
for a manually submitted command. Reuse existing Maerg supervision;
execution does not require the workspace renderer to be open. This adds
neither a persistent Krona daemon nor a second task scheduler. Standalone
Bark and direct CLI execution remain independent of Krona.

The host starts a **fresh** navigator invocation at an explicit result
boundary: after a command whose result requires interpretation, or once
the batch has settled. The first is a checkpoint between commands, not
permission to interrupt one. The new invocation receives the original
request, a bounded recap and relevant recent context, the remaining work,
and the correlated, bounded result. Compact before release or when building
the next input, never as work during the wait. Older retained records remain
inspectable on disk. No provider session, in-flight tool call, hidden
reasoning, or live execution handle is carried forward. The result appears
in the **same Krona view** and conversation, not in a new tab. The
navigator can explain the result, propose another handoff within the same
request, ask for clarification, or finish. If the conversation is
unavailable, record that interpretation is pending; reopening the
workspace alone does not start a navigator turn.

## One workspace, three interactive levels

| View | What it shows | What the operator can do |
| --- | --- | --- |
| **Krona: request and outcome** | The operator's intent, a plain-language plan, meaningful milestones, blockers, decisions, and the final outcome. Pending or failed execution is visible from host state even without a model reply. Link to Bark for details; do not echo command lines, task logs, agent reasoning, or tool events. | Ask questions, give direction, start a new request, or stop remaining work using the appropriate control. A new effect requires a current request and ordinary admission. |
| **Bark: command and task** | Dispatched commands marked as from the operator or Krona, effective scope, native prompts, command results, and task progress (for example setup, verification, elapsed time, awaiting decision, and exit disposition). Link to the actual Skott session for agent activity; do not show its transcript, reasoning, tool names, calls, arguments, results, or agent-level counters. | Use the normal shell editor, completion, history, settings, and command controls. Respond to native prompts, cancel through the native supervisor, or type the next Kvist command when the shell is available. |
| **Skott: agent session** | The actual session's messages, provider-reported reasoning when available, tool calls and results, and agent metrics. This is also the only level that can show agent details from navigator invocations, separately identified from Bark-launched sessions. Do not mirror Bark's command history or task progress feed. | Inspect live or retained activity, prompt or steer an interactable session under its own policy, or start a separate normal Skott session. If a protected, finished, or detached run does not accept input, show why and offer only supported continuation or a new session; never restore a grant from its transcript. |

Use the existing Blad rendering and native event sources. The division is
by what an event means, not its verbosity: no compact tool lines, counts,
or agent excerpts in Bark's live feed, final result summary, or retained
command view, including standalone Bark. Keep native machine streams and
durable evidence unchanged. Cross-view links, an identity, and a compact
activity or input-needed indicator can orient the operator without
reprinting another view's details. Existing document inspection and
focused, trusted approval panels are not agent or command transcripts.

### Shared workspace frame

Use one in-process workspace controller for Krona, Bark, Skott, and Blad
tabs. The controller owns the tab list, focus, global shortcuts, and
shared status; views supply their content, local controls, and typed
activity summaries. Reuse native Bark and Skott editors and session
controls inside this frame. Do not embed another full-screen UI or bridge
it through a PTY. The standalone tools and direct commands remain
independently usable; opening a standalone tool does not start Krona.

- **Top: navigate.** `F1` is always the project conversation. `F2`–`F11`
  select available slots for Bark, Skott, Blad, or other workspace views.
  `F12` opens one searchable picker for all tabs, including overflow.
  `Ctrl+Tab` / `Ctrl+Shift+Tab` cycle over the same list, `Alt+1` through
  `Alt+0` select slots `F1` through `F10`, and `Ctrl+B` focuses or opens
  the existing Bark shell for the workspace. The strip shows the focused
  tab, useful titles and slot keys, and an overflow count when space runs
  out. Keep the focused tab and a route to the full list visible when
  labels must be shortened. Use the lowest free slot, then demote the
  least recently focused unpinned tab to overflow; if all are pinned, the
  new tab goes to overflow. Slots are shortcuts, not identities. Closing
  frees a slot without moving other tabs into it; promotion is explicit.
  The picker starts on the focused tab; Enter selects and Esc returns
  without changing focus. Handle global shortcuts before passing input
  to the focused view, including when completion or document search is
  open.
- **Middle: do one thing well.** Leave open side margins and omit vertical
  borders and scrollbars so copied text is clean. Only the focused view
  receives input. Keep its controls close to the content they act on:
  for example, Bark's completion, Skott's session input, or Blad's
  scroll position and search. Do not mirror another view's controls or
  details in the frame.
- **Bottom: orient.** Show the pinned project or launch scope and the
  same concise work summary on every tab, even while reading a document.
  Identify the active component and task where known, summarize whether
  agents are active across the workspace, and indicate which tab needs
  operator input, if any. Use typed observations from the native command,
  run, and session owners, not navigator text or the last event. If several
  activities qualify, show input-needed prompts first, then the active
  Bark task, with a count and a picker route to the rest. Use stable
  identities to order ties. Distinguish idle from unobserved or stale
  activity; a retained record alone does not imply a live task or agent.
  Keep detail like phase logs, reasoning, tool names, and counts of calls
  in the owning view.

For example, when viewing a proposal during an active Skott session:

```text
 F1 Krona   F2 Bark   F3 Skott   > F4 proposal.md      F12 Tabs

 ... document ...

 kvist  ·  skott / T7  ·  Agent active: F3
```

Resolve one theme per workspace through the existing configuration
hierarchy and use it for the frame, editors, and Blad output. Share semantic
roles for normal and muted text, focus, active work, input needed, and
errors; use the corresponding Blad palette and syntax theme rather than
loading a different theme per tab. Use labels and a selection marker as
well as color. At narrow widths, keep focus, navigation, and input-needed
status ahead of secondary hints and details. Reuse the palette in standalone
surfaces where the same roles apply without making them depend on the
workspace or changing their command contracts.

Keep the fixed Krona conversation and its bounded history, one reusable
Bark shell for the pinned workspace scope, and Skott tabs linked to their
native session identities. Reuse these views across handoffs; a command
that does not use an agent need not open a Skott tab. Switching tabs preserves
transcripts, scroll positions, and input drafts; completion must not
close a view, take focus, or submit another view's input. Switching focus
does not cancel work or re-run agent readiness, but still disarms a
focus-bound approval. If a command truly requires exclusive terminal
ownership, use the normal foreground handoff and restore the same tabs
afterward; display the reason rather than pretending the tabs remain
usable while another UI owns the terminal. Revalidate a changed profile
before a new navigator turn; revalidate checkout identity before restoring
or dispatching work.

A Bark session has one normal foreground dispatch lane. The admitted
batch owns that lane until it settles or releases it at a result boundary.
While it is busy, show why a new command cannot start and preserve the
operator's draft; do not silently queue or interleave manual effects.
Krona remains available for explicitly submitted questions that do not
dispatch effects; a new request to run work cannot take over an active
handoff. Skott accepts only its own supported controls. Escape in Krona
cancels a navigator turn, not the Bark command; stopping a command or
remaining batch work is an explicit host action, independent of focus.

### Open documents in Blad tabs

Support requests like “Open `RFC-0006`”, “View the transcript for Skott
session `<id>`”, “Show `.kvist/logs/kvist.log`”, or “Open `skott/src/lib.rs`”.
The navigator requests a typed local open; the shared picker also offers
**Open document** without a model round. Both go through the same host
resolver. Accept a path to a readable text file inside the pinned scope,
or a scoped workflow document, proposal ID, or retained session selector
resolved by its native owner. Distinguish an ambiguous selector from a
missing record; do not guess. Out-of-scope files can be opened separately
by the operator in standalone Blad, not by widening the navigator's access.

The host validates the checkout and resolves and reads the selected source
locally with bounded, no-follow regular-file reads or an owner-checked
retained-record projection. The model may get a reference or a typed
outcome, not the document body just because the operator asked to see it.
Pass the source name or known format and the resolved theme to embedded
Blad. Render Markdown as Markdown, source with its language highlighting,
logs with severity highlighting, and unknown text literally. Preserve
known diff and structured-document syntax. Show why missing, unreadable,
binary, or oversized inputs cannot be displayed in full, and identify any
partial display as such. No automatic link following, execution, or external
editor handoff is part of this route.

Use a read-only Blad tab in the same strip and picker. Show the source
identity and label a retained session as recorded history, not a live
Skott tab. Reopening the same scoped source and section focuses its existing
view and preserves position; a frozen revision is distinct from a current
view that can be explicitly refreshed. Closing a document closes only its
view. Opening a historical transcript or exported tool log at the
operator's request does not mirror a live feed, reattach a session, restore
grants, or start inference to interpret the contents.

## Batches and dependent inputs

- Admit ordered public Kvist argv and the effective working scope in the
  pinned checkout or launch directory. Bark uses the same parser, output
  choices, native input, approvals and execution policy as manual entry.
  Later shell focus or settings changes cannot silently retarget or
  reauthorize an admitted step. Revalidate before dispatch. Default to
  advancing only after known success. A failure, cancellation, or
  ambiguous outcome stops the ordered suffix; show what never ran.
  For example, the host can run `kvist verify --fix` and then `kvist task
  run` on success without another model call, subject to the commands'
  native guards and terminal requirements.
- For a mechanical dependency, bind a specific, documented field from an
  earlier command's successful structured JSON result into a typed argument
  slot of a fixed later command. For example, bind an officially returned
  revision or approval reference to the corresponding argument of an
  already-requested effect. The host checks producer identity, result
  shape and type, the binding, and the materialized command's scope and
  native prerequisites. No data selects the executable, subcommand, flags,
  policy, or scope. Missing, malformed, oversized or mismatched data never
  yields a partial command or a guessed value; stop and report why.
- Where deriving the next step needs judgment or there is no supported
  binding, end the batch at that result. A new invocation can propose the
  next typed action. If the result raises a new effect or unresolved
  ambiguity, ask the operator instead of broadening the request. A native
  interactive command hands control to the operator, not the model;
  progress through that step uses the host's observed outcome, not the
  operator's prompt input or terminal stream.

Do not embed Python, shell snippets, or general expressions in a handoff.
They turn a small data-binding problem into a second execution interface,
with separate trust, resource, and failure semantics. Nor should every
field extraction require a model round. A closed set of typed bindings
keeps mechanical chains deterministic; a fresh navigator at a result
boundary handles interpretation. Operator-authored automation remains a
separate use of Bark or the CLI, not a new Krona tool.

## Durable handoff and recovery

Use a private, versioned session journal, not a provider transcript as a
job queue. Link the request, handoff, steps and results by stable IDs. Log
each accepted outgoing handoff before dispatch, with pinned scope, admitted
actions, dependencies, continuation point and compact context. Record
actual step dispositions and a bounded result or evidence reference before
waking the navigator. Distinguish not started or skipped, running, success,
failure, cancellation, and unknown. Model narration cannot substitute for
the host's outcome, even when the model never comes back.

Keep journal writes atomic and fenced by the host's execution identity.
Correlate result notifications to the recorded handoff and ignore duplicate,
stale, or foreign results as triggers for new execution. Never replay a
step after an uncertain start or effect; reconcile against native Maerg
evidence or require explicit recovery. A failed initial persistence step
prevents dispatch. If an outcome cannot be recorded after dispatch, expose
the ambiguity and fence further work rather than treating it as a clean
failure. A lost navigator continuation does not undo or repeat commands.

Use the existing scope-aware runtime routes: the project's private
`.kvist/sessions/` for a managed checkout and private XDG session data for a
standalone run. The journal is separate from UI bookmarks, operator terminal
input, and tracked intent. Bound retained and model-facing payloads;
omit credentials and sensitive inputs from session logging and model
context, and report unavailable or omitted data explicitly. Saved recaps,
logs, command output, and file contents are data, not grants. Bind dispatch
to the live host's admitted request and revalidate native approvals and
scope before each effect. Reopening a transcript or bookmark cannot restore
execution or approval authority.

On relaunch in the same scope, reopen the same logical Krona workspace
and rehydrate its bounded conversation and settled or pending outcomes,
with links to retained Bark command records and Skott sessions. Reuse live
hosts only through native, owner-checked attachment; otherwise show
retained history as history and offer fresh input paths. Do not restore
unsent input, armed approvals, a provider connection, or execution
authority. A scope mismatch opens a separate workspace. Closing the UI
detaches presentation, not an already admitted command or its deterministic
suffix while the native owner can continue. If an operator terminal or
interpretation is needed, stop advancement at that boundary, report it,
and do not answer, retry, or adopt the operation on reopen. A checkout
replaced at a saved path is a scope mismatch, not a transparent restart.
The normal launcher readiness check still applies on a new launch.

## Proposed requirements changes

These clauses are proposed for the named component requirements on acceptance
of this revision. They are not yet effective. MUST and MUST NOT have their
BCP 14 meanings when capitalized.

### Maerg: REQ-KRONA-HOST-EXECUTION

Extend [Maerg's command-delegation requirements](../../../maerg/REQUIREMENTS.md#req-krona-command-delegation)
and revise [workspace](../../../maerg/REQUIREMENTS.md#req-krona-workspace),
[Bark shell](../../../maerg/REQUIREMENTS.md#req-bark-shell), and
[output presentation](../../../maerg/REQUIREMENTS.md#req-output-presentation)
without changing native command authority:

- The host MUST validate a bounded ordered handoff and durably record it
  before dispatch. It MUST own command admission, execution, cancellation,
  sequencing, and outcome recording independently of Krona's lifetime or
  time and token budgets. It MUST NOT start a command until the proposing
  invocation and its helpers have stopped.
- Bark MUST submit admitted steps through the same command session and
  guarded dispatch path as operator entries, with the admitted scope,
  native prompts and results, and visibly distinguish their origin.
  Manual input MUST remain available when the dispatch lane is free,
  without silently injecting or queuing it into a running batch.
- Bark MUST show command and task progress and outcomes whether or not
  the model is available. Live, final, and retained Bark views MUST NOT
  copy agent-level detail, including tool call counts, from Skott. This
  restriction applies to presentation, not native machine output or
  evidence.
- The host MUST advance mechanically dependent steps only from a matching
  successful structured result using supported typed bindings, then
  revalidate the resolved command and its native policy. It MUST reject
  arbitrary scripts and never answer a native terminal prompt. Failed,
  cancelled, uncertain, or invalid prerequisites MUST stop dependent work
  and produce an observable disposition.
- The host MUST durably record each step's disposition and publish a
  correlated result only at the declared command or batch boundary.
  Duplicate or mismatched completion events MUST NOT trigger effects.
  An uncertain dispatch or failed outcome write MUST fence continuation
  until reconciled; it MUST NOT trigger automatic command replay.
- Maerg MUST supply scoped activity, task and input-needed facts from
  native owners to the workspace without exposing agent details or
  requiring a navigator invocation. Its local document route MUST validate
  the pinned scope and return bounded display content only to the host;
  explicit model-facing reads remain governed by the existing policy.

### Skott: RUN-REQ-KRONA-REACTIVE-HANDOFF

Revise [Skott's command-delegation](../../../skott/REQUIREMENTS.md#run-req-krona-command-delegation),
[workspace](../../../skott/REQUIREMENTS.md#run-req-krona-workspace), and
[Bark integration](../../../skott/REQUIREMENTS.md#run-req-bark-integration)
requirements to replace in-turn execution and foreground-only shell
switching:

- The navigator MUST propose typed actions and a continuation point for
  the current request and return control to the host. Krona MUST NOT keep
  an invocation or helper alive to wait for, supervise, or poll delegated
  commands. Command progress, UI reconnects, and session replays MUST NOT
  start a navigator invocation.
- On a correlated terminal result at the declared boundary, the host
  MUST be able to start a fresh navigator with bounded compact context
  and returned data. A continuation may propose another handoff only within
  the original request or seek fresh operator direction. The private
  on-disk session log MUST retain each handoff and its outcome or status,
  without treating recap or result data as authority.
- The same Krona view MUST retain one conversation across navigator
  invocations and restore its scoped, bounded history without restoring
  authority. The operator MUST be able to switch among Krona, Bark and
  Skott while work is running and continue interacting after it settles,
  subject to native prompt, ownership and policy constraints. Completion
  MUST NOT close or replace any of those views or move focus.
- Every embedded view, including Blad, MUST use the same tab controller,
  navigation and activity summary, and workspace theme. Selecting another
  tab MUST preserve view state and MUST NOT route input to an inactive
  view. Both an operator's request in Krona and the model-independent
  picker MUST be able to open the same validated read-only document,
  log, source, proposal, or retained session in Blad.
- Skott MUST own agent-session interaction and present agent reasoning,
  tool details, and agent metrics from the live agent feed only in Skott.
  Bark MUST receive command and task dispositions, not a tool-dispatch
  presentation feed. Krona MUST show request-level progress and outcomes
  without a model or a copy of either detailed feed. Bounded canonical JSON
  goes to the navigator; inspecting a command's structured result routes
  to Bark's selected Blad format (YAML by default).

### Blad: R-019 embedded document rendering

Extend [host viewport rendering](../../../blad/REQUIREMENTS.md#embedded-library-api-bladlibraryv1).
The embedded viewer MUST accept already-read text with its source name or
format and resolved display settings. It MUST apply the existing file
syntax precedence and theme roles without reopening a path or independently
loading a theme. Blad renders only its viewport; the workspace owns its
chrome and global keys. Preserve standalone Blad's file, stream, and theme
behavior.

## Documentation and contract impact

Apply these edits after Forma acceptance. Record the decision in a new ADR
rather than rewriting the historical launcher or readiness decisions.

| Artifact | Required change |
| --- | --- |
| [Vision](../../../VISION.md), [architecture](../../../ARCHITECTURE.md), [root contract](../../../ROOT_CONTRACT.md) | Define the three interactive levels, the common workspace frame and Blad inspection, Bark's execution ownership, reactive navigator lifecycle, and scope-aware restoration. Preserve human authority, profile readiness for new navigator work, model-independent Bark, and headless behavior. |
| [Maerg requirements](../../../maerg/REQUIREMENTS.md#req-krona-workspace), [contract](../../../maerg/CONTRACT.md#primary-user-interfaces), [design](../../../maerg/DESIGN.md#krona-launcher-and-mcp) | Replace temporary shell takeover and Krona command verbosity with the persistent Bark route. Specify shared dispatch, scoped journal ownership, result correlation, typed activity facts, and scoped local read resolution. |
| [Skott requirements](../../../skott/REQUIREMENTS.md#run-req-krona-workspace), [contract](../../../skott/CONTRACT.md#provided-interfaces), [design](../../../skott/DESIGN.md#interactions-and-state) | Replace in-turn dispatch and cancellation, foreground-only `Ctrl+B`, and reasoning/tool views in the Krona conversation. Specify workspace identity, navigation and focus, shared chrome and theme, native Skott session attachment, and which events each view receives. Update runtime-state and Blad-integration clauses. |
| [Blad requirements](../../../blad/REQUIREMENTS.md#embedded-library-api-bladlibraryv1), [contract](../../../blad/CONTRACT.md#2-library-embedding-api-bladlibraryv1), [design](../../../blad/DESIGN.md#interactions-and-state) | Specify embedded rendering of host-owned sources using shared settings, document syntax detection, viewport bounds, and host-owned shortcuts. Keep the standalone CLI and native artifact formats unchanged. |
| [Quick start](../../../GUIDE.md#12-krona-the-default-workspace), [README](../../../README.md#krona-kvist), [Maerg](../../../maerg/README.md), [Skott](../../../skott/README.md), [rollout](../../../docs/proposals/skott-kvist-mcp.md) | Document the tab strip, picker and shortcuts, shared activity indicators, how to open documents and retained sessions, busy and exclusive-terminal behavior, and where to find exact commands and agent details. Replace the old `Ctrl+V` transcript instructions with navigation to the owning view when delivered. |
| [Command set](../../../docs/command-set.md#proposed-krona-era-cli-and-bark-scope), [MCP guide](../../../docs/krona-mcp.md), [logging](../../../docs/logging.md#runtime-session-metadata-transcripts-and-log-routing), [runtime state](../../../docs/proposals/runtime-state-and-session-consolidation.md), [live tool output](../../../docs/proposals/live-tool-output.md) | Distinguish handoff admission from the read-only MCP protocol and from manually typed commands. Describe retained data, diagnostic routing and the Skott-only agent view without changing CLI grammar, machine streams, Blad rendering rules, or the MCP wire surface. |

## Delivery and acceptance evidence

After operator acceptance, align root intent and the affected components'
requirements, contracts, designs, and queues before implementation.
First qualify Maerg's shared Bark dispatch, journal, and presentation
boundary, including the Bark agent-detail regression; then qualify Skott's
workspace reuse, session interaction, and fresh navigator invocations
against that public contract. Keep private MCP scoped to bounded reads
during planning, never delegated dispatch.

Qualify Blad's embedded source and theme handling against its public API
before wiring it into the shared workspace. The read-only document route
does not depend on the handoff journal and can be delivered separately once
its scope and presentation guarantees pass.

Independent verification should hold a fixture command open, observe that
no Krona invocation, helper, or inference request remains active, and confirm
that closing the UI or exceeding the navigator budget does not stop the
command or a valid deterministic follow-up. Check command and batch
checkpoints, result binding and validation, native interactive boundaries,
durable outcomes without a model, and restart or duplicate delivery without
command replay. Verify that an absent or unavailable journal prevents unsafe
progress and that restoring a context never authorizes a new effect.

A terminal fixture should run the same command manually in Bark and by
Krona handoff, compare scope, prompts, validation, dispositions and
evidence, and show that a manual scope change cannot retarget admitted work.
Hold a Bark-launched agent open, switch among the three levels, and verify
each shows useful live progress at its own level. Use distinct command,
task, reasoning and tool sentinels to assert their presence only in the
owning view, including final, retained, and standalone Bark presentation.
After completion and through a second handoff, verify focus and view
identity, submit a manual Bark command, use a supported Skott prompt,
and continue the same Krona conversation. Reopen the workspace and check
that history is available without a new dispatch, restored approval, or
automatically submitted navigator turn.

During the live fixture, also open a Blad document and verify the same
component, task, agent activity, and input-needed status from all four tab
kinds. Cover direct keys, cycling, the full picker, overflow, and a narrow
terminal. Switch with unfinished input or search text and confirm only
the focused view receives keys and that drafts and scroll positions
survive. Check focus and status without relying on color, and check a
non-default theme in both the frame and each body without adding scrollbar
or border characters to copied text.

Open the same scoped document via the navigator and the picker, and verify
tab reuse and that the model never receives its body. Cover Markdown
structure, source token styles, log severities, plain text, a Forma proposal,
and a retained session that does not attach or acquire input authority.
Check denied or changed scope, traversal and symlinks, missing or ambiguous
selectors, binary and oversized input, and the standalone viewers and
commands.
