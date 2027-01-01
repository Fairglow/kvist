# Krona hands off command execution and resumes on results

## Problem

[RFC-0005](../RFC-0005/proposal.md) lets an explicit operator request
delegate work through public Kvist commands. Today, captured commands run
inside the navigator turn and share its time and cancellation budget.
Foreground dispatch can also depend on the model finishing its reply.
Neither should be true for a command that might take milliseconds or days.

## Decision

Make the navigator a short-lived planner and interpreter, not a command
runner. It proposes an ordered, bounded batch of public Kvist actions and
hands it to the host with a continuation point and a compact context. The
host validates and durably accepts the handoff. The navigator invocation,
its model stream, and its private helpers end **before** the first command
starts. Dispatch then needs no further model reply. No Krona worker, timer,
poller, or waiting model call stays active during command execution.
Command progress does not wake the navigator.

The Maerg-side host owns sequencing, native execution, cancellation, and
recording results. It may expose those results through a separate operator
view, but command execution must not depend on an open Krona UI. This adds
neither a persistent Krona daemon nor a second task scheduler. Use Maerg's
existing command and task execution paths, including their supervision
where required. Bark and direct CLI execution remain independent of Krona.

The host starts a **fresh** navigator invocation at an explicit result
boundary: after a command whose result requires interpretation, or once
the batch has settled. The first is a checkpoint between commands, not
permission to interrupt one. The new invocation receives the original
request, a bounded recap and relevant recent context, the remaining work,
and the correlated, bounded result. Compact before release or when building
the next input, never as work during the wait. Older retained records remain
inspectable on disk. No provider session, in-flight tool call, hidden
reasoning, or live execution handle is carried forward. The navigator can
explain the result, propose another handoff within the same request, ask
for clarification, or finish.

## Batches and dependent inputs

- Admit ordered public Kvist argv in the pinned checkout or launch scope.
  Default to advancing only after known success. A failure, cancellation,
  or ambiguous outcome stops the ordered suffix; show what never ran.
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

## Proposed requirements changes

These clauses are proposed for the named component requirements on acceptance
of this revision. They are not yet effective.

### Maerg: REQ-KRONA-HOST-EXECUTION

Extend [Maerg's command-delegation requirements](../../../maerg/REQUIREMENTS.md#req-krona-command-delegation)
without changing native command authority:

- The host MUST validate a bounded ordered handoff and durably record it
  before dispatch. It MUST own command admission, execution, cancellation,
  sequencing, and outcome recording independently of Krona's lifetime or
  time and token budgets. It MUST NOT start a command until the proposing
  invocation and its helpers have stopped.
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

### Skott: RUN-REQ-KRONA-REACTIVE-HANDOFF

Revise [Skott's command-delegation requirements](../../../skott/REQUIREMENTS.md#run-req-krona-command-delegation)
to replace in-turn command execution:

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
- The operator MUST be able to inspect actual dispatch and exit dispositions
  without model availability or verbose payload display. Preserve the
  distinction between JSON fed to the navigator and optional YAML shown
  through Blad.

## Delivery and acceptance evidence

After operator acceptance, reconcile the Krona lifecycle language in the
root intent and split delivery into the Maerg execution and journal boundary,
then Skott's fresh-invocation integration against that public contract. Record
the accepted decision and align both components' requirements, contracts,
designs, and queues before implementation. Keep the private MCP path scoped
to bounded reads during planning, never delegated dispatch.

Independent verification should hold a fixture command open, observe that
no Krona invocation, helper, or inference request remains active, and confirm
that closing the UI or exceeding the navigator budget does not stop the
command or a valid deterministic follow-up. Check command and batch
checkpoints, result binding and validation, native interactive boundaries,
durable outcomes without a model, and restart or duplicate delivery without
command replay. Verify that an absent or unavailable journal prevents unsafe
progress and that restoring a context never authorizes a new effect.
