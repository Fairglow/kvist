# Forma: proposal lifecycle and new-work intake

**Status:** Proposed project practice and Maerg subsystem. This document
neither accepts a specific proposal nor describes a shipped `forma.*` API.

## What goes through Forma

Forma (Swedish for “to shape”) turns an idea into a reviewable change, then
tracks how that direction becomes approved work. It owns proposals and
their delivery references, not component intake, task execution, or a new
source of architectural intent. [Krona](skott-kvist-mcp.md) is the
conversational entry; Bark and the CLI provide an equivalent deterministic
path. Existing Maerg operations remain the authority for artifact changes
and task scheduling. [Sovra](decision-engine.md) owns decisions about
paused work, not the acceptance of material new direction.

| Situation                                                                                                            | Path                                                                                                                                                                                 |
| -------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Ask whether an idea is feasible                                                                                      | Discuss it. No durable proposal, model escalation, or workflow change is implied.                                                                                                    |
| Internal, local, low-risk work with no consumer-visible, authority or material architectural change                  | Use Maerg's [new-work planning](../task-authoring.md) and exact approval directly. Do not waive applicable review.                                                                   |
| Change public behavior, topology, direction, or authority; make a materially costly, risky or hard-to-reverse change | Draft and explicitly accept a Forma proposal before approving delivery. When in doubt, use Forma.                                                                                    |
| Unblock a task without material direction change                                                                     | Use Sovra and the exact frozen decision plan.                                                                                                                                        |
| Resolve a pause by changing direction                                                                                | Link the pause to Forma, accept the direction, then separately prepare and confirm a current Sovra resolution. Coordinate queue edits so there is one authoritative plan per change. |

In discussion preserve the operator's problem, desired outcome, and
stakeholders. Read the current scoped intent, ADRs, plans, implementation
evidence and queues as authorized. Call out overlap, conflicting work,
tradeoffs, constraints and the likely owner. Do not assume permission to
inspect peer internals, alter files, or disclose evidence to another model.
Normal optional conversation history may exist, but unsubmitted discussion
is not a proposal or a durable workflow record.

## Lifecycle

| Stage                                  | What is durable and what is authorized                                                                                                                                                                                                                                                                                  |
| -------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Draft**                              | On explicit request, retain a proposal ID and revision. New edits create a new revision. No intent, queue or execution effects.                                                                                                                                                                                         |
| **In review**                          | Freeze the review subject. Record scoped advisory feedback, its provenance and any approved acknowledgement or exception where policy requires. Findings are not decisions or compliance evidence.                                                                                                                      |
| **Accepted / rejected**                | The operator records the disposition and rationale against that exact revision. Acceptance approves direction for planning, not the proposed edits, task admission, deployment or any other effect. Requested changes return to a new draft and invalidate old review/acceptance for that revision's successor.         |
| **Delivery prepared**                  | Materialize scoped, frozen previews of affected intent, dependency/queue changes, retirements and evidence requirements. Validate each through its own Maerg path. A proposal may have several delivery slices; an accepted proposal can still be unscheduled.                                                          |
| **Scheduled / in delivery**            | Separate exact confirmations apply the approved intent and task sets. Track each slice's operation and evidence references; do not infer acceptance from a scheduled task or execution success.                                                                                                                         |
| **Delivered / superseded / withdrawn** | Record the disposition with reasons and evidence. Delivered means the agreed delivery criteria were verified and the human closed the proposal. Closing the proposal does not accept a component implementation; an accepted but abandoned direction needs an explicit superseding or withdrawal record, never erasure. |

Reviews and confirmations bind canonical worktree identity, proposal
revision/digest and affected baselines. Do not allow comments, chat,
timestamps, filenames or the latest alias alone to authorize anything.
Distinguish rejected drafts from a blocked or fenced delivery slice. On
an interrupted apply, inspect the durable Maerg operation before allowing
another and show what was or was not applied.

### Author a proposal that can be reviewed

For repository-authored design notes such as this one, keep the Markdown
in [`docs/proposals/`](.) and index it in [`docs/README.md`](../README.md).
An operational Forma proposal in a managed project is not required to
live under `docs/`. Its Markdown tells the story; typed metadata holds
identity, revision, review, disposition and links. Write:

- **Problem, scope, and recommendation:** desired outcome, non-goals,
  alternatives and why the preferred option is better.
- **Baseline and impact:** what exists, affected components and consumers,
  which artifacts and queues change, overlaps or obsolete work, and what
  evidence supports the claims.
- **Behavior and authority:** user workflow, ownership, permissions and
  boundaries, persistent effects, failures, recovery and tradeoffs.
- **Delivery:** independently usable increments, dependencies, verification
  and exit/rollback criteria. Record unresolved design choices and their
  consequences explicitly.

Record a superseding or new ADR in [`docs/decisions/`](../decisions/) when
acceptance changes architectural direction, topology or an authority
boundary. Ordinary bounded proposals do not need a numbered ADR. The ADR
records a decision; the proposal explains and tracks the change. Neither
replaces the applicable `VISION.md`, `ARCHITECTURE.md`, root contract or
component intent. Follow the [root contract](../../ROOT_CONTRACT.md) and
[ADR 0002](../decisions/0002-advisory-document-review.md) for controlled
intent review; reviewing a proposal does not satisfy review of a later
exact intent bundle.

## Turn accepted direction into work

1. **Existing component:** prepare a typed plan referencing the accepted
   proposal revision. Show exact intent changes and task additions,
   updates and retirements. Each task traces to a requirement; if a new
   requirement is needed, include it in the change. Order tests,
   implementation, security audit, then independent compliance review.
   Apply through Maerg only after separate exact approval.
2. **New component or subcomponent:** establish topology in the approved
   [architecture](../../ARCHITECTURE.md) and follow
   [ADR 0008](../decisions/0008-top-level-workspace-peer-components.md) for
   top-level placement. An architect-approved topology change records
   the ADR and component-table update. A child within an existing
   boundary uses the immediate parent contract and its own adjacent
   artifacts. Write and accept local intent before queuing implementation.
3. **Changing paused work:** use the linked Sovra plan if it owns those
   edits; do not independently apply the same task changes through Forma.
   If new direction supersedes tasks, include the retirements and affected
   dependants in the relevant preview. Completed, live or fenced work
   cannot be withdrawn. Preserve history and reasons; do not mark obsolete
   work done or discard its effects.
4. **Merger, removal or rollout:** record consumer and dependency impact,
   staged transitions and preserved evidence. Remove obsolete work from the
   path of new execution by an approved disposition, not by deleting queue
   records. If a live or fenced operation prevents an exact transition,
   report the affected slice as blocked; wait or use normal recovery first.

For a component slice, replacements and retirements should become
admissible together through a guarded transaction, or remain blocked.
Each component delivery slice maps directly to Maerg's
[new-work planning](../../maerg/CONTRACT.md#new-work-planning) (`NewWorkPlan`),
producing:

- Explicit document diffs against `REQUIREMENTS.md`, `CONTRACT.md`, and `DESIGN.md`.
- Ordered task definitions (additions, updates, retirements) tracing to requirements.
- Standard five-phase verification gates (implementation white-box tests, public
  contract tests, source review, security audit, compliance review).

For multi-component work, do not claim project-wide atomic application:
stage exact slices in dependency order, record each outcome, and prevent
affected work from running against mixed incompatible baselines before
offering such a rollout. If those guards do not exist yet, refuse automation
and require an explicitly sequenced operator change. Unrelated work can
continue. Never paper over a partially applied change by changing a status
line or automatically reverting someone else's edits.

## MCP and persistence

Expose a `forma.*` namespace with versioned JSON schemas on the same
project-scoped Maerg connection as Sovra. Start with `list` and `get`:
stable proposal/revision IDs, state, claimed impact and references to
documents, review, decisions and delivery operations. Add bounded
`prepare_draft` and `preview_delivery` only with explicit user intent for
any retained preparation or additional inference. Replies carry references
and validation results, not approval credentials. Confirm acceptance,
disposition, and application through the host-only action path; never
expose them as model-callable mutations. The CLI uses the same typed records
and transactions.

#### Project store layout and metadata schema

Keep bounded, inspectable, VCS-trackable proposal Markdown and versioned
core metadata in a Maerg-owned project store outside the five-artifact
discovery set.

- Repository design notes (architectural proposals for Kvist itself) reside
  in `docs/proposals/` and are indexed in `docs/README.md`.
- Operational proposals in a managed workspace reside under
  `.kvist/proposals/<proposal_id>/`:
  - `proposal.md`: CommonMark proposal narrative.
  - `metadata.json`: Versioned JSON schema (schema version 1):
    ```json
    {
      "schema_version": 1,
      "proposal_id": "PRP-001",
      "revision": 1,
      "digest": "sha256:7f9a2b...",
      "title": "Unattended upgrade negotiation",
      "target_components": ["sav", "maerg"],
      "status": "draft",
      "created_at": "2026-12-02T10:00:00Z",
      "updated_at": "2026-12-02T10:00:00Z",
      "review_receipt": null,
      "disposition": null,
      "delivery_slices": [
        {
          "slice_id": "sav-upgrade",
          "target_component": "sav",
          "sequence_order": 1,
          "status": "unscheduled",
          "plan_id": null,
          "plan_digest": null,
          "linked_tasks": []
        }
      ]
    }
    ```

Revisions increment monotonically on content or metadata edits, recalculating
`digest` and invalidating prior reviews or acceptances. Record delivery links to
canonical task and operation evidence rather than copying it into a second queue.
Keep raw model conversations, credentials and private operational diagnostics out
of tracked content. Report partial or invalid records explicitly; do not infer
authority from a Markdown status line or import.

#### `forma.*` tool schemas

- **`forma.list`**: Query workspace proposals.
  - _Parameters_: `status` (string, optional: filter by status),
    `component` (string, optional: filter by affected component),
    `limit` (integer, optional, default 20, max 100), `cursor` (string, optional).
  - _Result_: `schema_version` (1), `total_count` (integer),
    `items` (array of objects: `proposal_id`, `revision`, `digest`, `title`,
    `status`, `target_components`, `updated_at`), `next_cursor` (optional string).
- **`forma.get`**: Retrieve a full proposal, its review, and delivery slice statuses.
  - _Parameters_: `proposal_id` (string, required), `revision` (integer, optional:
    defaults to latest).
  - _Result_: `metadata` (object matching metadata schema above),
    `content_markdown` (string), `review_receipt` (optional object: `reviewer`,
    `reviewed_at`, `findings_count`, `receipt_digest`),
    `delivery_slices` (array of delivery slice objects with live task progress).
- **`forma.prepare_draft`**: Create or update a proposal draft.
  - _Parameters_: `proposal_id` (string, optional: omit for new proposal),
    `title` (string, required), `target_components` (array of strings, required),
    `content_markdown` (string, required), `rationale` (string, required).
  - _Result_: `proposal_id` (string), `revision` (integer), `digest` (string),
    `validation_errors` (array of strings), `is_valid` (boolean).
- **`forma.preview_delivery`**: Stage an exact `NewWorkPlan` for an accepted proposal's slice.
  - _Parameters_: `proposal_id` (string, required), `revision` (integer, required),
    `slice_id` (string, required).
  - _Result_: `ActionDescriptor` (see [Krona ActionDescriptor contract](skott-kvist-mcp.md#authority-and-the-operator-experience)):
    `action_id`, `action_type: "apply_delivery_slice"`, `plan_id`,
    `plan_digest`, `proposal_id`, `slice_id`, `target_component`,
    `summary_markdown`, `documents_changed: array of paths`,
    `tasks_added: array of IDs`, `tasks_updated: array of IDs`,
    `tasks_retired: array of IDs`, `requires_run: false`, `requires_commit: false`,
    `cli_invocation: ["kvist", "proposal", "delivery", "apply", "<proposal_id>", "--slice", "<slice_id>", "--approve", "<plan_digest>"]`.

#### Operator confirmation actions

Only human operators via Krona's host confirmation panel or the deterministic CLI
may accept or reject proposals or apply delivery slices:

- Accept direction:
  `kvist proposal accept <PROPOSAL_ID> --revision <REV> --digest <SHA256> --rationale "<TEXT>"`
- Reject direction:
  `kvist proposal reject <PROPOSAL_ID> --revision <REV> --digest <SHA256> --rationale "<TEXT>"`
- Apply delivery slice:
  `kvist proposal delivery apply <PROPOSAL_ID> --slice <SLICE_ID> --approve <PLAN_DIGEST>`

Model tools cannot mutate proposal disposition or apply delivery slices.

## Delivery and verification

Deliver in four phases synchronized with Krona's decision gates:

1. **Practice and read-only views** ([Krona Gate 1](skott-kvist-mcp.md#delivery-and-decision-gates)):
   Use this guide for author-written proposals. Define versioned records and
   existing-vs-proposed state in Maerg; expose `forma.list` and `forma.get`
   projections in CLI/MCP and embedded Blad preview. Verify project discovery
   is unchanged and reads do not write or infer.
2. **Draft to decision** ([Krona Gate 4](skott-kvist-mcp.md#delivery-and-decision-gates)):
   Implement `forma.prepare_draft` and human disposition commands (`accept`,
   `reject`). Verify that edits invalidate old review/authorizations, acceptance
   alone produces no queue or intent changes, and model-generated confirmations
   cannot apply or accept anything.
3. **Delivery and retirement** ([Krona Gate 4](skott-kvist-mcp.md#delivery-and-decision-gates)):
   Implement `forma.preview_delivery` generating exact `NewWorkPlan`s. Reuse
   exact new-work and decision operations. Verify rejected/stale deliveries,
   concurrent edits, live or fenced retirement refusal, partial recovery, task
   traceability and paused-work handoff. Demonstrate a linked Sovra decision still
   requires a separate confirmation and does not apply its edits twice.
4. **Project-wide changes** ([Krona Gates 4 & 5](skott-kvist-mcp.md#delivery-and-decision-gates)):
   Deliver guarded multi-component sequencing only after fixtures show safe
   interruption and continued operation of unaffected work. Rehearse a topology
   change (updating `ARCHITECTURE.md` and workspace membership) and a superseding
   proposal.

On approval, update Maerg's requirements, contract, design and ordered
queue for the proposal records and exact-delivery paths, and Skott's for
Krona integration. Define project-level acceptance separately before
offering it; update the affected project intent/ADRs and any component
bundles only through the applicable accepted process. Follow the project's
tests-first and independent evidence workflow. No existing queues are
retired by this document.
