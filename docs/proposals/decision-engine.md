# Sovra: decisions that unblock work

**Status:** The deterministic `decision` commands, bounded Krona inbox/detail
reads, and trusted application of an already prepared plan have shipped.
See the [private wire contract](../krona-mcp.md) for current schemas. Broader
Sovra tools and controls below are a proposal. The primary guided workflow
belongs in [Krona](skott-kvist-mcp.md); all decision commands remain
available in Bark (standalone or from Krona) and direct CLI use.

## Purpose and ownership

Sovra means to sift or select. It helps the operator answer three questions:
**What needs a decision? What would each choice change? What happens after
I choose?** It owns the intake, discovery and disposition of explicit
workflow questions. It is a subsystem of Maerg, not a new queue, a UI, or a
separately deployed server. Maerg retains execution and mutation authority.
[Forma](forma.md) is for new or material changes to approved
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
   [Maerg's authenticated plan and guarded transaction](../../maerg/CONTRACT.md#sovra-decision-interface);
   show the exact intent/queue edits, prerequisites, disposition and any
   required review or exception. Preparation returns an `ActionDescriptor`
   to Krona's host. Preparing is not choosing.
4. **Apply only after confirmation.** Krona's trusted host consumes the
   `ActionDescriptor` and presents **Apply choice and schedule** (or
   **Dismiss pause**); neither the model nor model-rendered text dispatches
   it. Apply consumes a host-bound capability for Maerg's exact transaction;
   `cli_invocation` is an operator reference, not tool-supplied input. Apply does not start
   a run, commit, or accept an implementation. Existing independent work can
   continue, and an owning scheduler may later pick up newly ready tasks within
   its approved scope. Show the outcome and remaining count without selecting
   another decision.

**Defer** leaves the pause untouched. **Dismiss** is a distinct, reasoned
action for a false alarm: it returns only the selected pause to `pending`,
retaining its evidence and dependencies. **Withdraw** is not dismissal:
it retires eligible work with an exact preview of any dependent changes.
Keep withdrawal in the existing explicit command path until its own
confirmation workflow is qualified.

### Forma linkage for material direction changes

When resolving a pause requires changing approved public contracts, topology,
or architectural direction, the decision links to [Forma](forma.md):

1. The operator or navigator recognizes that resolving the pause requires
   a material direction change and opens a Forma proposal draft.
2. The pause remains in `awaiting-decision`, recording `linked_forma_proposal_id`.
3. The operator reviews and accepts the Forma proposal direction (`RFC-XXXX`).
4. The host's resolution preparation receives `forma_proposal_id`, `forma_revision`,
   and `forma_digest`. Maerg verifies that the referenced proposal is in
   `accepted` status with zero `proposal.md` drift and binds that exact
   proposal `(revision, digest)` into the resulting `DecisionPlan`.
5. The operator confirms the resolution via Krona's host action panel or the
   deterministic CLI. Applying the plan applies the local intent and queue updates,
   unblocks the paused task,
   and appends the `SovraLink` entry to `metadata.json.linked_decisions` in the
   Forma proposal. This coordinates queue edits so there is exactly one
   authoritative plan per change.

## MCP and durable state

Expose `sovra.*` read tools with versioned JSON schemas on the local
Maerg MCP connection. Initial `list`/`get` are bounded, read-only projections
over the same state as the CLI: no generation, recovery or opportunistic
writes. Return stable component/task/decision identity, pause revision,
typed choices, blockers and evidence references. A later `compare` tool can
compare existing choices without writing or starting a model. Preparation,
dismissal previews that create a record, and advisory inference are
explicitly requested host operations with disclosed effects. Tool results
carry references, not operator approval capabilities. Bark continues to
expose ordinary `kvist decision` commands, not a second decision subsystem.
Do not scrape descriptions, Markdown or printed CLI shortcuts into typed
requests.

#### Proposed read tool schemas

- **`sovra.list`**: Query the project-wide decision inbox.
  - _Parameters_: `component` (string, optional: filter by component),
    `limit` (integer, optional, default 20, max 100), `cursor` (string, optional).
  - _Result_: `schema_version` (1), `total_open` (integer),
    `uninspected_components` (array of string paths),
    `items` (array of objects: `component`, `task_id`, `task_title`,
    `pause_reason`, `pause_timestamp`, `revision`, `has_options`,
    `status`: `"awaiting-decision"` | `"approval-queued"`),
    `next_cursor` (optional string).
- **`sovra.get`**: Retrieve detailed pause brief and choices for one task.
  - _Parameters_: `component` (string, required), `task_id` (string, required).
  - _Result_: `component` (string), `task_id` (string), `task_title` (string),
    `pause_revision` (string), `pause_reason` (string),
    `retained_evidence` (array of objects: `path`, `excerpt`, `phase`),
    `options` (array of objects: `option_id`, `summary`, `consequences`,
    `recommendation`), `linked_forma_proposal_id` (optional string),
    `status` (`"awaiting-decision"` | `"approval-queued"`).
- **`sovra.compare`**: Request structured comparison of decision options.
  - _Parameters_: `component` (string, required), `task_id` (string, required),
    `options` (array of strings, optional: compare subset of options).
  - _Result_: `consequences` (array of
    objects: `option_id`, `impact_summary`, `affected_files`, `affected_tasks`),
    `advisory_recommendation` (optional object: `option_id`, `rationale`, `confidence`).
#### Proposed host preparation schemas

- **Prepare resolution**: Stage an exact decision resolution plan.
  - _Parameters_: `component` (string, required), `task_id` (string, required),
    `pause_revision` (string, required), `option_id` (string, optional),
    `guidance` (string, optional: custom operator instruction),
    `forma_proposal_id` (string, optional: `RFC-NNNN`),
    `forma_revision` (integer, optional),
    `forma_digest` (string, optional: canonical `sha256:...`).
  - _Result_: `ActionDescriptor` (see [Krona ActionDescriptor contract](skott-kvist-mcp.md#authority-and-the-operator-experience)):
    `action_id`, `action_type: "apply_decision_resolution"`, `plan_id`,
    `plan_digest`, `target_component`, `target_task`, `summary_markdown`,
    `frozen_preview_ref`, `requires_run: false`, `requires_commit: false`,
    `cli_invocation: ["kvist", "decision", "<component>", "apply", "<plan_id>", "--approve", "<plan_digest>"]`.
- **Preview dismissal**: Stage a decision pause dismissal for false alarms.
  - _Parameters_: `component` (string, required), `task_id` (string, required),
    `pause_revision` (string, required), `reason` (string, required).
  - _Result_: `ActionDescriptor`: `action_id`, `action_type: "dismiss_decision"`,
    `target_component`, `target_task`, `summary_markdown`,
    `cli_invocation: ["kvist", "decision", "<component>", "dismiss", "<task_id>", "--reason", "<reason>"]`.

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
and revisions; do not mutate the queue on receipt. Persist the approved action
under `.kvist/decisions/queued_approvals/<component>.json` containing `plan_id`,
`plan_digest`, `task_id`, `pause_revision`, `approved_at`, and `status: "queued"`.
Display **Approval queued** (decision still open), **Applied** (durable mutation),
or **Needs review** (drift or recovery required). An advisory preference without
an exact preview is never a queued approval.

Reconcile under Maerg's ordinary component lock on relevant run events or
workspace reopen. Use the existing transaction and attempt/checkpoint
fences. Drift or another pause invalidates the approval. A lost
acknowledgment is reconciled with recorded state, never replayed against a
new pause. Cancellation of an advisory model request cannot steer or cancel
protected work. No new daemon or scheduler is needed.

## Delivery and Bark transition

Reuse the applicable inbox, typed choice, approved-apply, dismissal,
concurrency and discussion criteria from Maerg's
[requirements](../../maerg/REQUIREMENTS.md#req-sovra-decision-engine),
[contract](../../maerg/CONTRACT.md#sovra-decision-interface), and
[design](../../maerg/DESIGN.md#sovra-decision-workspace). The planned Bark
view and private decision shortcuts overlap Krona's target. Replan
unshipped work on acceptance; do not retire existing Bark controls or its
deterministic CLI commands (`kvist decision ...`). Revise
Maerg and Skott intent and replan the affected
[Maerg queue](../../maerg/TODOS.yaml). Preserve existing task IDs and
attempt references, including the blocked first inbox test. Recover or
explicitly dispose of fenced work before replacing its tasks; give each
retirement/replacement a reason and keep review evidence.

Deliver in four phases synchronized with Krona's decision gates:

1. **Read-only projection and Krona rendering** ([Krona Gate 1](skott-kvist-mcp.md#delivery-and-decision-gates)):
   `sovra.list` and `sovra.get` projections over Maerg queue state; render inbox
   and choice briefs in Krona; offline inspection without provider.
2. **Apply-only of a prepared plan** ([Krona Gate 2](skott-kvist-mcp.md#delivery-and-decision-gates)):
   Host-owned confirmation panel consuming a frozen plan and dispatching
   through the same Maerg transaction as `kvist decision COMPONENT apply`;
   prove the model cannot dispatch apply.
3. **Explicit preparation and dismissal** ([Krona Gate 4](skott-kvist-mcp.md#delivery-and-decision-gates)):
   Host-only exact preparation, dismissal, custom guidance, and task
   withdrawal previews. Keep their deterministic command paths.
4. **Deferred exact approval and advisory discussion** ([Krona Gate 4](skott-kvist-mcp.md#delivery-and-decision-gates)):
   `sovra.compare`, decision discussion session via Sav, queued approvals for
   busy components (`queued_approvals/<component>.json`), and automatic
   checkpoint reconciliation.

Use deterministic fixtures with two components, a blocked non-decision,
truncated/missing/stale evidence, a fake model, and a held-open run. Prove that
offline reads do not invoke a model or change project bytes; an exact approval
schedules only the reviewed work and starts no run; false or stale approvals never
mutate the queue; and restart, partial writes and cross-component contention
preserve the distinction between queued, applied and fenced. Verify chronological
decision evidence, CLI/MCP parity, and typed action isolation before cutover.
