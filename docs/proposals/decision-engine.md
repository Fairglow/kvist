# Sovra: decisions that unblock work

**Status:** Proposed target for human review, not a shipped MCP interface.
Maerg's deterministic `decision` commands and durable decision plans already
exist. This proposal replaces the planned Bark decision view with a
conversation in [Krona](skott-kvist-mcp.md), not the existing CLI.

## Purpose and ownership

Sovra means to sift or select. It helps the operator answer three questions:
**What needs a decision? What would each choice change? What happens after
I choose?** It owns the intake, discovery and disposition of explicit
workflow questions. It is a subsystem of Maerg, not a new queue, a UI, or a
separately deployed server. Maerg retains execution and mutation authority.
[Forma](proposal-lifecycle.md) is for new or material changes to approved
direction; Sovra is for an open decision. Use both when resolving a pause
requires accepting a material change. Accepting a Forma proposal does not
resolve the Sovra decision.

## Interaction

1. **Find decisions.** “What needs my input?” shows the project-wide inbox
   grouped by component, in queue order. Show counts, known bindings, and
   incomplete inspection distinctly from an empty inbox. Filter without
   changing state. Ordinary blockers are not decisions; show them separately.
   The first intake source is Maerg's `awaiting-decision` tasks.
2. **Understand and discuss.** Show the question, affected scope, what is
   waiting, comparable consequences and any advisory recommendation, with
   certainty and origin labeled. Follow a validated reference in a read-only
   Blad tab for background, or discuss in Krona with revision-scoped context.
   Do not invent missing choices or silently invoke an architect model.
   Explicit requests can generate choices or run a tool-free support
   discussion. Local browsing remains available without inference.
3. **Prepare the choice.** Identify the exact task, pause and option revision;
   never treat a label, row number or a similar regenerated option as
   identity. Allow custom guidance or typed manual input. Reuse
   [Maerg's authenticated plan and guarded transaction](../../maerg/CONTRACT.md#deterministic-decisions);
   show the exact intent/queue edits, prerequisites, disposition and any
   required review or exception. Preparing is not choosing.
4. **Apply only after confirmation.** Krona's trusted host presents
   **Apply choice and schedule**; neither the model nor model-rendered
   text dispatches it. Apply does not start a run, commit, or accept an
   implementation. Existing independent work can continue, and an owning
   scheduler may later pick up newly ready tasks within its approved scope.
   Show the outcome and remaining count without selecting another decision.

**Defer** leaves the pause untouched. **Dismiss** is a distinct, reasoned
action for a false alarm: it returns only the selected pause to `pending`,
retaining its evidence and dependencies. **Withdraw** is not dismissal:
it retires eligible work with an exact preview of any dependent changes.
Keep withdrawal in the existing explicit command path until its own
confirmation workflow is qualified. A material change of direction goes
through Forma; the pause stays open until a separately approved resolution
matches the current state.

## MCP and durable state

Expose a `sovra.*` tool namespace with versioned JSON schemas on the local
Maerg MCP connection. Initial `list`/`get` are bounded, read-only projections
over the same state as the CLI: no generation, recovery or opportunistic
writes. Return stable component/task/decision identity, pause revision,
typed choices, blockers and evidence references. Put later `compare`,
`prepare_resolution`, and dismissal preview behind typed requests;
preparation that persists records or uses inference requires explicit user
direction and disclosure. Tool results carry references to plans, not
operator approval capabilities. The model surface has no apply, dismiss,
withdraw, run or acceptance tool. Bark continues to expose ordinary
`kvist decision` commands, not a second decision subsystem. Do not scrape
descriptions, Markdown or printed CLI shortcuts into typed requests.

Use Maerg's existing decision records as the authoritative history. Preserve
the original pause and its evidence alongside preparation, approval,
disposition, and failure records. Decision discussion is advisory and scoped
to the selected revision. No notebook or conversation is needed to recover
the authoritative state. A malformed queue, unavailable brief, stale option
or interrupted transaction is an explicit result, not a new decision or an
implicit approval.

### Busy targets and recovery

An unrelated run must not disable browsing, discussion or admitted actions
for an available component. In the first mutation slice a busy component
returns a conflict. In the later deferred-approval slice, persist only an
authenticated, exact operator-approved action with its bound identities
and revisions; do not mutate the queue on receipt. Display **Approval
queued** (decision still open), **Applied** (durable mutation), or **Needs
review** (drift or recovery required). An advisory preference without an
exact preview is never a queued approval.

Reconcile under Maerg's ordinary component lock on relevant run events or
workspace reopen. Use the existing transaction and attempt/checkpoint
fences. Drift or another pause invalidates the approval. A lost
acknowledgment is reconciled with recorded state, never replayed against a
new pause. Cancellation of an advisory model request cannot steer or cancel
protected work. No new daemon or scheduler is needed.

## Delivery and Bark transition

Reuse the applicable inbox, typed choice, approved-apply, dismissal,
concurrency and discussion criteria from Maerg's
[requirements](../../maerg/REQUIREMENTS.md#req-sovra-workspace),
[contract](../../maerg/CONTRACT.md#sovra-decision-workspace), and
[design](../../maerg/DESIGN.md#sovra-decision-workspace). The planned Bark
view, private navigation, shortcuts and Split cutover are superseded in the
target, not silently retired in the current intent. On acceptance, revise
Maerg and Skott intent and replan the affected
[Maerg queue](../../maerg/TODOS.yaml). Preserve existing task IDs and
attempt references, including the blocked first inbox test. Recover or
explicitly dispose of fenced work before replacing its tasks; give each
retirement/replacement a reason and keep review evidence.

Deliver in order: read-only projection and Krona rendering; apply-only of a
prepared plan; explicit preparation and dismissal; deferred exact approval
and advisory discussion. Use deterministic fixtures with two components, a
blocked non-decision, truncated/missing/stale evidence, a fake model, and a
held-open run. Prove that offline reads do not invoke a model or change
project bytes; an exact approval schedules only the reviewed work and
starts no run; false or stale approvals never mutate the queue; and restart,
partial writes and cross-component contention preserve the distinction
between queued, applied and fenced. Verify chronological decision evidence,
CLI/MCP parity, and typed action isolation before cutover.
