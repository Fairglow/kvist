# Forma: Proposal Lifecycle, Planning Intake, and Delivery Orchestration

**Status:** The foundation store, deterministic CLI, and bounded Krona
`forma.list`/`forma.get` reads exist. The [private wire contract](../krona-mcp.md)
describes the shipped projection. The expanded lifecycle and native Krona
actions below are proposed; see [Delivery and verification](#8-delivery-and-verification).

Companion specifications:

- [Greenfield Onboarding, Rust Bootstrap, and Project-Level Acceptance](greenfield-onboarding-and-project-acceptance.md)
  — pre-init entry, vision-to-component progressive creation, and root intent
  acceptance.
- [Internal Task Ledger](internal-task-ledger.md) — a proposed Maerg
  storage backend, not a dependency of Forma or Krona's interfaces.
- [Sovra: Decisions That Unblock Work](decision-engine.md) — intake and
  resolution of paused tasks (`awaiting-decision`).
- [Krona: Kvist's Conversational Workspace](skott-kvist-mcp.md) — multi-tab TUI,
  host confirmation panels, and `ActionDescriptor` dispatch.

---

## 1. Purpose, Scope, and Authority Boundaries

**Forma** (Swedish for *"to shape"*) is Maerg's planning intake, proposal
lifecycle, and delivery orchestration subsystem. It turns a human idea or
change request into a reviewable, versioned proposal, captures explicit human
direction acceptance, and orchestrates staged, hash-bound delivery slices into
Kvist's authoritative artifacts and queues.

### Core invariants

1. **Human sovereignty over intent and authorization:** The human operator
   always controls direction, reviews, acceptance, and effect application. No
   model tool, advisory review, comment, filename, or chat message can accept a
   proposal, mutate controlled artifacts, or write task queues.
2. **User freedom to edit prose and code directly:** The operator may edit any
   human-facing document (`VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`,
   component `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, source code, and
   `proposal.md`) directly in any editor or VCS workflow outside Kvist. Kvist
   never locks the user out of their files; instead, Kvist detects hash drift
   and requires explicit validation and acceptance before automated execution
   proceeds.
3. **Forma is intake and orchestration, never the living source of truth:**
   Living truth resides in `VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`,
   component `REQUIREMENTS.md`/`CONTRACT.md`/`DESIGN.md`, and ADRs in
   `docs/decisions/`. Proposals are point-in-time change vehicles that become
   immutable historical records once closed.
4. **Strict separation of authority stages:**
   - **Discussion** (conversational exploration) produces no durable state.
   - **Drafting / syncing** records a versioned proposal revision; it has zero
     intent, queue, or execution effects.
   - **Review** records nonbinding advisory findings bound to an exact
     `(revision, digest)`.
   - **Acceptance** approves *direction for planning only*; it mutates zero
     living documents and queues zero tasks.
   - **Delivery staging** prepares exact, frozen previews (`ActionDescriptor`s)
     validated by Maerg's own artifact and queue validators.
   - **Delivery application** executes a separate, host-confirmed, hash-bound
     transaction per slice.
   - **Proposal closure (`delivered`)** records that delivery criteria were met;
     it does not substitute for component acceptance or task verification.

### Routing table: what goes through Forma?

| Situation | Authoritative path |
| :--- | :--- |
| Explore whether an idea is feasible | Discuss in Krona or locally. No durable proposal, model escalation, or workflow change is implied. |
| Start a new project from an idea (empty directory or uninitialized repo) | Start a `greenfield_project` Forma proposal (RFC-0001); see [Greenfield Onboarding](greenfield-onboarding-and-project-acceptance.md). |
| Material change to public contract, system topology, architectural direction, authority boundary, or high-risk / costly / hard-to-reverse change | Draft, review, and explicitly accept a Forma proposal before staging delivery slices. |
| Direct human edit to `VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`, or component `REQUIREMENTS.md`/`CONTRACT.md`/`DESIGN.md` outside Kvist | Edit freely in any editor/VCS. Kvist detects staleness automatically; validate and accept via `kvist project accept` or `kvist component accept`. See [Governance enforcement policy](#governance-enforcement-policy-exit-code-5). |
| Local, internal, low-risk work within a single component with no consumer-visible contract or topology change | Use Maerg's `task plan` and exact approval directly. Do not waive applicable review. |
| Unblock a paused task (`awaiting-decision`) without changing approved direction | Use [Sovra](decision-engine.md) and its exact frozen decision plan. |
| Resolve a paused task by changing approved direction or contract | Link the pause to a Forma proposal, accept the proposal direction, then separately stage and confirm one authoritative Sovra resolution bound to `(proposal_id, revision)`. Never apply the same queue edits twice. |

### Governance enforcement policy (Exit Code 5)

Maerg reserves process **Exit Code `5`** for Forma governance violations
(invalid state transitions, mismatched revision/digest, unsynced proposal
drift, or missing required proposal authorization).

To uphold both **user freedom to edit** and **strong agent governance**:

- **Agent-staged changes:** Any agent-staged `NewWorkPlan`, `DecisionPlan`, or
  topology change that modifies `CONTRACT.md`, `ARCHITECTURE.md`,
  `ROOT_CONTRACT.md`, or component boundaries **MUST** reference an accepted
  Forma proposal `(proposal_id, revision, digest)`. Missing or stale linkage
  fails closed with Exit Code `5`.
- **Direct human edits:** Saving edits to any human-facing document is never
  gated. When the human runs `kvist component accept` or `kvist project accept`,
  enforcement is governed by project configuration in `kvist.toml`:
  ```toml
  [forma]
  require_proposal_for_contract_changes = false  # default: advisory for direct human edits
  ```
  - When `false` (default): Kvist validates and accepts the human's direct edit
    normally (subject to ADR-0002 advisory review policy) and notes whether a
    Forma proposal was linked.
  - When `true` (strict governed repositories): `component accept` /
    `project accept` requires either `--proposal <RFC-XXXX>` referencing an
    accepted revision whose baseline matches, or an explicit
    `--exception "<REASON>"` recorded in the acceptance ledger. Kvist never
    traps the repository owner out of their own workspace.

---

## 2. Canonical Storage Layout, Identifiers, and Data Model

### Single canonical store

All operational Forma proposals in a Kvist-managed project live in one
deterministic, VCS-tracked project store:

```text
<project>/
└── .kvist/
    └── proposals/
        ├── RFC-0001/
        │   ├── proposal.md      # Human-authored CommonMark narrative
        │   └── metadata.json    # Maerg-owned typed metadata (schema_version: 1)
        └── RFC-0002/
            ├── proposal.md
            └── metadata.json
```

Rules:

1. **VCS visibility:** `.gitignore` MUST ignore runtime directories under
   `.kvist/` while explicitly allowing `!/.kvist/proposals/` so proposals are
   version-controlled alongside project intent.
2. **Outside component discovery:** `.kvist/proposals/` sits outside component
   directories and never alters component discovery.
3. **Distinction from repository design notes:** Kvist's own specification docs
   live in `docs/proposals/` and are indexed in `docs/README.md`. Operational
   workspace proposals governed by Maerg live exclusively in
   `.kvist/proposals/<PROPOSAL_ID>/`. Maerg never performs uncontrolled sideways
   scanning of arbitrary directories to discover proposals.
4. **No status authority in Markdown:** `proposal.md` holds pure CommonMark
   prose (no YAML frontmatter carrying `status`, `reviews`, or `revision`).
   All identity, revision, digest, review, disposition, and delivery authority
   lives exclusively in `metadata.json`.
5. **Directory-per-proposal:** Using `<PROPOSAL_ID>/` instead of
   `RFC-XXXX-<slug>.md` keeps paths stable if the proposal title is refined,
   cleanly separates human prose (`proposal.md`) from machine-validated JSON
   (`metadata.json`), and allows future bounded sidecars (e.g., staged slice
   previews) without polluting the narrative file.

### Proposal identifiers

- Canonical ID format: **`RFC-NNNN`** (uppercase `RFC-` followed by a 4-digit
  zero-padded decimal sequence starting at `RFC-0001`, expanding naturally past
  `RFC-9999`).
- **Branch collision handling:** Sequential IDs can collide when two parallel
  Git branches each create `RFC-0005`. `kvist proposal list` and `kvist doctor`
  detect duplicate/corrupt directories and malformed IDs explicitly; before
  merging or accepting an unaccepted draft, `kvist proposal renumber <OLD> <NEW>`
  (draft-only) resolves branch collisions cleanly without rewriting accepted
  history.

### Required proposal narrative structure (`proposal.md`)

A reviewable proposal narrative SHOULD contain clear sections covering:

1. **Problem, scope, and recommendation:** desired outcome, non-goals,
   alternatives considered, and why the chosen direction is preferable.
2. **Baseline and impact:** current state, affected components and consumers,
   root/component artifacts affected, overlaps or superseded work, and
   supporting evidence.
3. **Behavior and authority:** user workflow, ownership, permissions and
   boundaries, persistent effects, failure modes, recovery, and tradeoffs.
4. **Delivery and exit criteria:** independently deliverable slices,
   dependencies, verification criteria, and unresolved design choices.

### Typed metadata schema (`metadata.json`, `schema_version: 1`)

```json
{
  "schema_version": 1,
  "proposal_id": "RFC-0001",
  "revision": 1,
  "digest": "sha256:7f9a2b...",
  "content_sha256": "sha256:3c81d4...",
  "title": "Branchless shelves for unfinished tasks",
  "kind": "direction_change",
  "target_components": ["maerg"],
  "provenance": "user",
  "status": "accepted",
  "created_at": "2026-12-04T10:00:00Z",
  "updated_at": "2026-12-04T12:00:00Z",
  "worktree_fingerprint": "git:ab12cd34...",
  "baseline_revisions": {
    "ARCHITECTURE.md": "sha256:...",
    "maerg/CONTRACT.md": "sha256:..."
  },
  "review_receipts": [
    {
      "review_id": "rev-0001",
      "revision": 1,
      "digest": "sha256:7f9a2b...",
      "role": "architect",
      "reviewer": "claude-sonnet",
      "verdict": "concerns_noted",
      "findings_count": 2,
      "receipt_digest": "sha256:9e01...",
      "reviewed_at": "2026-12-04T11:00:00Z",
      "acknowledged_at": "2026-12-04T11:30:00Z"
    }
  ],
  "disposition": {
    "decision": "accepted",
    "revision": 1,
    "digest": "sha256:7f9a2b...",
    "rationale": "Approved direction for detached task shelves.",
    "decided_by": "operator",
    "decided_at": "2026-12-04T12:00:00Z"
  },
  "supersedes": null,
  "superseded_by": null,
  "linked_decisions": [],
  "related_adrs": [],
  "delivery_slices": [
    {
      "slice_id": "maerg-shelves",
      "kind": "component_delivery",
      "target_component": "maerg",
      "sequence_order": 1,
      "depends_on": [],
      "status": "scheduled",
      "plan_id": "plan-001",
      "plan_digest": "sha256:...",
      "linked_tasks": ["T-041", "T-042"]
    }
  ]
}
```

#### Enumerated field values

- **`kind`**:
  - `greenfield_project` — initial vision, architecture, root contract, and
    component topology from an uninitialized project.
  - `direction_change` — material product or architectural direction change.
  - `contract_change` — consumer-visible interface, schema, CLI, or semantic
    contract modification.
  - `topology_change` — adding, splitting, merging, or retiring components.
  - `decision_escalation` — direction change escalated from a paused Sovra
    decision.
- **`provenance`**: `user` | `architect` | `navigator` (origin of the current
  revision's content).
- **`status`** (governance state): `draft` | `in_review` | `accepted` |
  `rejected` | `withdrawn` | `superseded` | `delivered`.
- **`review_receipts[].role`**: `architect` | `security-reviewer` | `operator`.
- **`review_receipts[].verdict`**: `ready` | `concerns_noted` | `recommend_revise`
  (strictly advisory; never gates acceptance by severity).
- **`delivery_slices[].kind`**:
  - `root_documents` — `VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`,
    `kvist.toml`, workspace manifests.
  - `adr` — numbered ADR under `docs/decisions/`.
  - `component_bootstrap` — creating a new component directory, build manifest
    (e.g., Rust crate + workspace membership), and initial `REQUIREMENTS.md`,
    `CONTRACT.md`, `DESIGN.md`, `IMPL.md`.
  - `component_delivery` — Maerg `NewWorkPlan` (intent document patches +
    ordered 5-phase tasks in Maerg's internal task ledger).
  - `sovra_link` — authoritative Sovra `DecisionPlan` resolving a paused task
    under the newly accepted direction.
- **`delivery_slices[].status`**: `unscheduled` | `staged` | `scheduled` |
  `in_progress` | `blocked` | `completed` | `retired`.

### Canonical subject digest specification

Every review receipt, disposition, and delivery slice binds to an exact
**canonical subject digest** (`digest`), computed deterministically without
circularity:

1. Compute `content_sha256 = "sha256:" + lowercase_hex(SHA256(proposal.md_raw_bytes))`.
   (Raw UTF-8 bytes of `proposal.md`; line-ending or prose edits always change
   the digest.)
2. Construct the canonical subject object with fixed key order and compact JSON
   serialization (no insignificant whitespace, UTF-8):
   ```json
   {"content_sha256":"sha256:...","kind":"...","proposal_id":"RFC-0001","revision":1,"schema_version":1,"target_components":["maerg"],"title":"..."}
   ```
   (`target_components` sorted lexicographically and deduplicated.)
3. Compute `digest = "sha256:" + lowercase_hex(SHA256(canonical_json_bytes))`.

Mutable lifecycle fields (`status`, `updated_at`, `review_receipts`,
`disposition`, `delivery_slices`, `linked_decisions`, `superseded_by`) are
excluded from the subject digest so recording a review, accepting a revision,
or tracking delivery progress never invalidates the digest of the approved
subject. Editing `proposal.md`, `title`, `kind`, or `target_components` ALWAYS
changes the digest and requires a monotonic `revision` increment.

---

## 3. Lifecycle State Machine

Forma strictly separates **Proposal Governance State** (`status`) from
**Delivery Slice Progress** (`delivery_slices[].status`). A proposal with three
slices does not lose its `accepted` governance state while slice 1 completes,
slice 2 runs, and slice 3 waits.

```mermaid
stateDiagram-v2
    [*] --> draft : new / import
    draft --> draft : edit / sync (revision++)
    draft --> in_review : submit (no drift)
    draft --> withdrawn : withdraw (operator)

    in_review --> draft : edit / sync (revision++, invalidates receipts)
    in_review --> accepted : accept (operator + rev + digest + rationale)
    in_review --> rejected : reject (operator + rev + digest + rationale)
    in_review --> withdrawn : withdraw (operator)

    accepted --> draft : revise / sync (revision++, invalidates acceptance)
    accepted --> delivered : close (operator + criteria verified)
    accepted --> superseded : supersede (operator + successor accepted)
    accepted --> withdrawn : withdraw (operator + reason)

    rejected --> [*]
    withdrawn --> [*]
    superseded --> [*]
    delivered --> [*]
```

### Normative transition table

| From | To | Command / Actor | Mandatory guards | Side effects |
| :--- | :--- | :--- | :--- | :--- |
| *(none)* | `draft` | `proposal new` or `proposal import` (Host/CLI) | Valid `RFC-NNNN`, no existing directory, valid UTF-8 Markdown | Writes `proposal.md` + `metadata.json` (`revision: 1`, computed `digest`). |
| `draft` | `draft` | `proposal sync` or `proposal import --into` (Host/CLI) | `proposal.md` valid UTF-8 and changed (or metadata updated) | `revision += 1`, recomputes `content_sha256` & `digest`, sets `provenance`. |
| `draft` | `in_review` | `proposal submit` (Host/CLI) | **Zero hash drift** (`proposal.md` matches `content_sha256`), non-empty narrative | Freezes subject for advisory review; captures `baseline_revisions` snapshot. |
| `in_review` | `in_review` | `proposal review` (Host/CLI invoking role) | **Zero hash drift**, exact `(revision, digest)` match | Appends `ReviewReceipt` to `review_receipts[]`. Never mutates `status`. |
| `in_review` | `draft` | `proposal sync` / `proposal revise` (Host/CLI) | Operator explicitly reconciles external edit or requests changes | `revision += 1`, recomputes `digest`, clears active disposition; prior receipts remain as historical entries tied to earlier revision. |
| `in_review` | `accepted` | `proposal accept` (Operator ONLY) | **Zero hash drift**, exact `--revision` and `--digest`, non-empty `--rationale`, required advisory review acknowledged or explicit `--exception` | Records `disposition` (`accepted`), sets `status: "accepted"`. Zero document/queue writes. |
| `in_review` | `rejected` | `proposal reject` (Operator ONLY) | **Zero hash drift**, exact `--revision` and `--digest`, non-empty `--rationale` | Records `disposition` (`rejected`), sets `status: "rejected"`. Immutable archive. |
| `accepted` | `draft` | `proposal sync` / `proposal revise` (Host/CLI) | No live/in-progress delivery slices (or explicit `--force-revise` creating new revision while preserving prior slice audit) | `revision += 1`, recomputes `digest`, clears `disposition`, resets `status: "draft"`. |
| `accepted` | `delivered` | `proposal close` (Operator ONLY) | All non-retired delivery slices `completed`, no unsynced drift, non-empty verification summary | Sets `status: "delivered"`. Proposal becomes an **immutable historical archive**. |
| `accepted` | `superseded` | `proposal supersede` (Operator ONLY) | Valid successor `--by <RFC-YYYY>` exists and is `accepted`, non-empty `--rationale` | Sets `status: "superseded"`, `superseded_by: "RFC-YYYY"`, links successor's `supersedes`. |
| `draft`, `in_review`, `accepted` | `withdrawn` | `proposal withdraw` (Operator ONLY) | Non-empty `--rationale`; if `accepted`, no live/fenced slices in flight | Sets `status: "withdrawn"`, records rationale. Immutable archive; never erases files. |

### Immutability and historical preservation

- **Terminal states (`delivered`, `rejected`, `withdrawn`, `superseded`) are
  immutable.** Once closed, Kvist refuses mutations to `metadata.json` and
  reports any external modification to `proposal.md` as an archival integrity
  warning in `kvist doctor`.
- **Living truth absorption without reference erasure:** When a proposal is
  delivered, its durable facts MUST already live in `VISION.md`,
  `ARCHITECTURE.md`, `ROOT_CONTRACT.md`, component docs, and `docs/decisions/`
  ADRs. **Do not delete delivered proposals or rewrite historical references**
  in task ledgers, ADRs, Sovra logs, or Git history. `forma.list` hides
  terminal proposals by default (`--all` shows them), keeping the active view
  clean while preserving complete audit lineage.

---

## 4. User Authority, External Edits, and Drift Reconciliation

Kvist treats the human's editor and Git repository as first-class tools, never
as adversaries.

### 1. Direct edits to `proposal.md` (Hash-Drift Model)

1. The user opens `.kvist/proposals/RFC-0005/proposal.md` in any editor (`hx`,
   `vim`, Zed, VS Code) and edits freely — no lock, no pre-edit gate.
2. On the next `forma.list`, `forma.get`, `kvist proposal show`, or transition
   attempt, Maerg computes the live SHA-256 of `proposal.md` and compares it to
   `metadata.json.content_sha256`.
3. If they differ, Maerg reports **`drift_detected: true`** (showing both
   recorded and observed hashes) and **blocks `submit`, `review`, `accept`,
   `reject`, `preview_delivery`, and `delivery apply`** with Exit Code `5` and
   an actionable message:
   > `RFC-0005 has unsynced edits to proposal.md; run 'kvist proposal sync RFC-0005' to record a new user-authored revision.`
4. Running `kvist proposal sync RFC-0005` in `:bark` or the direct CLI (or,
   in the target design, confirming the host's exact sync preview in Krona):
   - Validates the file is non-link, bounded, valid UTF-8 Markdown.
   - Increments `revision`, updates `content_sha256` and `digest`, sets
     `provenance: "user"`, and transitions `in_review` or `accepted` back to
     `draft` so stale reviews/acceptances cannot silently cover edited text.
   - Preserves the user's bytes untouched.

### 2. Adopting an external Markdown file (`proposal import`)

When the user drafts a design note outside `.kvist/proposals/` (for example,
`~/notes/caching-idea.md` or an unstructured file in a repo):

- **New proposal:** `kvist proposal import <FILE> --title "<TITLE>" --kind <KIND> --target <COMP>...`
  copies the validated Markdown into `.kvist/proposals/RFC-NNNN/proposal.md`,
  creates `metadata.json` (`revision: 1`, `provenance: "user"`, `status: "draft"`),
  and **leaves the source file untouched**.
- **New revision of an existing proposal:** `kvist proposal import <FILE> --into <RFC-NNNN>`
  replaces `proposal.md` atomically, increments `revision`, recomputes `digest`,
  records `provenance: "user"`, and invalidates prior review/acceptance.
- Validation failures leave existing files untouched and report the exact
  failing rule.

### 3. Direct edits to living intent documents and source code

- Editing `VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`, component
  `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, or source code **does not go
  through `proposal import`**.
- Kvist detects edits to living intent automatically via its existing
  content-hash staleness checks:
  - Component docs → `kvist component validate` + `kvist component accept`
    (with ADR-0002 advisory review or exception).
  - Root project docs → `kvist project validate` + `kvist project accept` (see
    [Greenfield Onboarding & Project Acceptance](greenfield-onboarding-and-project-acceptance.md)).
- Forma reads and updates queues through Maerg, regardless of the active
  backend. `TODOS.yaml` remains the current artifact; the
  [proposed ledger](internal-task-ledger.md) would be engine-owned storage.

---

## 5. Orchestrating Delivery: Greenfield Projects & Direction Changes

Forma uses **one unified delivery-slice model** for both brand-new projects and
changes to existing projects. Every slice is staged as an exact preview,
validated by its authoritative Maerg validator, and applied only after an
explicit, separate host confirmation.

### Typed delivery slices and dependency order

| Order | Slice `kind` | Authoritative Maerg target | Acceptance gate after apply |
| :--- | :--- | :--- | :--- |
| 1 | `root_documents` | `VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`, `kvist.toml`, workspace manifest (`Cargo.toml`, `rust-toolchain.toml`) | `kvist project validate` + `kvist project accept` |
| 2 | `adr` | `docs/decisions/NNNN-<slug>.md` | Verified by Maerg ADR schema/numbering check + human confirmation |
| 3 | `component_bootstrap` | New component scaffold, build manifest stub, and an initialized queue through Maerg | `kvist component validate` + `kvist component accept` |
| 4 | `component_delivery` | Existing component `NewWorkPlan` (exact intent patches + ordered 5-phase tasks recorded by Maerg) | Exact `NewWorkPlan` digest confirmation + `kvist component accept` if intent changed |
| 5 | `sovra_link` | Linked Sovra `DecisionPlan` resolving an `awaiting-decision` pause | Single authoritative Sovra confirmation (`kvist decision <COMP> apply`) |

### Multi-component sequencing and safety rules

1. **No fake global atomicity:** Multi-component proposals are delivered as an
   explicitly ordered DAG (`sequence_order` + `depends_on` on `delivery_slices`).
   Provider/parent components are always sequenced before consumers.
2. **Baseline drift check:** Before applying any slice, Maerg rechecks:
   - The proposal is still `accepted` with zero hash drift and exact
     `(revision, digest)`.
   - Every `depends_on` slice is `completed` (and its target component/project
     intent is accepted, not stale).
   - Target files match the staged preview's exact pre-image hashes.
   - No live/fenced operation lock is held on the target (`TargetBusy`).
3. **Partial rollout resilience:** If slice 2 of 3 fails or is interrupted:
   - Slice 1's durable outcome remains recorded (`completed`).
   - Slice 2 is marked `blocked` with its durable Maerg operation reference;
     unaffected peer components continue normally.
   - Maerg never auto-reverts prior committed slices or masks partial state by
     faking a status field.
4. **Retirements and superseded work:** Obsolete tasks are retired through
   Maerg's guarded queue transaction with explicit reasons (never deleted or
   falsely marked `completed`). Live, completed, or fenced work cannot be
   withdrawn until settled or recovered.

---

## 6. CLI and MCP (`forma.*`) Interface Specification

The deterministic CLI (`kvist proposal ...`) and the Krona MCP namespace
(`forma.*`) share the exact same Maerg domain logic, validators, canonical
digest function, and state. Operators can reach every shipped command in
Krona through `:bark` or use it directly without Krona. The tables describe
the target interface; installed CLI help lists current commands and options.

### Deterministic CLI (`kvist proposal`)

All commands support `--json` for structured machine output and render human
output through Blad.

| Command | Purpose | Authority |
| :--- | :--- | :--- |
| `kvist proposal new <TITLE> [--kind <KIND>] [--target <COMP>...] [--id <RFC-NNNN>]` | Create a new draft proposal template in `.kvist/proposals/<ID>/`. | Host/Operator |
| `kvist proposal list [--status <STATUS>] [--component <COMP>] [--all]` | List proposals (active by default; `--all` includes terminal states) with live drift flags. | Read-only |
| `kvist proposal show <ID>` | Render full proposal narrative, typed metadata, live drift status, reviews, and slice statuses. | Read-only |
| `kvist proposal sync <ID> [--title <T>] [--target <COMP>...]` | Reconcile external edits to `proposal.md` into a new `user`-authored revision. | Host/Operator |
| `kvist proposal import <FILE> [--into <ID> \| --title <T> --kind <K> --target <C>...]` | Adopt an external Markdown file as a new proposal or new revision. | Host/Operator |
| `kvist proposal submit <ID>` | Freeze draft (`draft` → `in_review`) and capture baseline artifact digests. | Host/Operator |
| `kvist proposal review <ID> --role <architect\|security-reviewer\|operator> [--verdict <V>] [--findings <N>]` | Run or record a scoped advisory review bound to `(revision, digest)`. | Host/Operator |
| `kvist proposal accept <ID> --revision <R> --digest <SHA256> --rationale "<TEXT>" [--exception "<TEXT>"]` | Accept proposal direction for planning (no document/queue writes). | **Operator ONLY** |
| `kvist proposal reject <ID> --revision <R> --digest <SHA256> --rationale "<TEXT>"` | Reject proposal direction (immutable archive). | **Operator ONLY** |
| `kvist proposal withdraw <ID> --rationale "<TEXT>"` | Withdraw draft, in-review, or unscheduled accepted proposal. | **Operator ONLY** |
| `kvist proposal supersede <ID> --by <RFC-YYYY> --rationale "<TEXT>"` | Mark accepted proposal superseded by an accepted successor. | **Operator ONLY** |
| `kvist proposal close <ID> --summary "<TEXT>"` | Mark accepted proposal `delivered` after all slices complete. | **Operator ONLY** |
| `kvist proposal delivery preview <ID> --slice <SLICE_ID>` | Stage an exact frozen delivery preview and emit its `ActionDescriptor`. | Read / Stage |
| `kvist proposal delivery apply <ID> --slice <SLICE_ID> --approve <PLAN_DIGEST>` | Apply an exact staged delivery slice through Maerg's guarded transaction. | **Operator ONLY** |

### MCP tools (`forma.*`) — read projections

Every `forma.*` tool runs over the project-scoped Maerg MCP connection
alongside `kvist.*` and `sovra.*`. No model tool persists a draft, launches a
review, stages a durable slice, or changes project state. Blad displays the
proposal body and previews locally through validated references.

1. **`forma.list`** *(read-only)*
   - *Params:* `status` (optional enum), `component` (optional string),
     `include_closed` (optional bool, default `false`), `limit` (default `20`,
     max `100`), `cursor` (optional string).
   - *Result:* `schema_version: 1`, `total_count`, `items[]` (`proposal_id`,
     `revision`, `digest`, `title`, `kind`, `status`, `target_components`,
     `drift_detected`, `updated_at`, `slice_summary`), `next_cursor`.
2. **`forma.get`** *(read-only)*
   - *Params:* `proposal_id` (required `RFC-NNNN`).
   - *Result:* Bounded revision metadata, `drift_detected` (bool),
     `observed_content_sha256`, delivery slice summaries, and a validated
     local document reference, not the proposal body.

### Host-only preparation and actions (proposed)

These are typed Maerg operations, not MCP methods. When explicitly requested,
the host can prepare and display a frozen
[`ActionDescriptor`](skott-kvist-mcp.md#authority-and-the-operator-experience).
It dispatches only the Maerg operation bound to the confirmed preview, not
displayed command text. Retention and model use require separate disclosure
and consent.

1. **Prepare draft** *(staging only — returns `ActionDescriptor`)*
   - *Params:* `proposal_id` (optional `RFC-NNNN`; omit for new), `title`,
     `kind`, `target_components[]`, `content_markdown`, `rationale`.
   - *Behavior:* Validates Markdown and metadata, checks that an existing
     proposal is not in a terminal state or externally drifted (refuses to
     silently clobber user edits!), stages the draft payload in Maerg's
     isolated staging area, and returns an `ActionDescriptor`
     (`action_type: "forma_write_draft"`, `staged_digest`, `diff_preview`,
     `cli_invocation`).
2. **Prepare sync** *(staging only — returns `ActionDescriptor`)*
   - *Params:* `proposal_id` (required).
   - *Behavior:* Computes a diff between recorded and live `proposal.md` and
     binds the observed digest to the host confirmation. If the bare CLI sync
     would accept new bytes, it is not equivalent to that exact action.
3. **Prepare review** *(staging only — returns `ActionDescriptor`)*
   - *Params:* `proposal_id`, `role` (`architect` | `security-reviewer`).
   - *Behavior:* Verifies zero drift and `in_review` status; stages a bounded,
     read-only review run descriptor (never invokes an external model silently
     without user consent).
4. **Preview delivery** *(staging only — returns `ActionDescriptor`)*
   - *Params:* `proposal_id`, `revision`, `digest`, `slice_id`.
   - *Behavior:* Verifies proposal is `accepted`, zero drift, prerequisites
     satisfied, and target not busy (`TargetBusy`); materializes the exact
     slice preview (`root_documents`, `adr`, `component_bootstrap`,
     `component_delivery`, or `sovra_link`), validates it against Maerg's
     artifact/queue rules, and returns an `ActionDescriptor` with
     `frozen_preview_ref`, changed file list, task additions/updates/retirements,
     `requires_run: false`, `requires_commit: false`, and exact
     `cli_invocation: ["kvist", "proposal", "delivery", "apply", "<ID>", "--slice", "<SLICE_ID>", "--approve", "<PLAN_DIGEST>"]`.

Acceptance, rejection, withdrawal, superseding, and closure are NEVER exposed
as MCP mutation tools; Krona renders dedicated host confirmation controls that
invoke the deterministic `kvist proposal accept|reject|withdraw|supersede|close`
CLI commands bound to the exact `(proposal_id, revision, digest)`.

---

## 7. Failure Modes, Concurrency, and Recovery

| Failure scenario | Required behavior |
| :--- | :--- |
| External edit to `proposal.md` before `submit`/`accept`/`apply` | Detected immediately via `content_sha256` mismatch; fails closed with Exit Code `5` and instructs `kvist proposal sync <ID>`. User's edit is never overwritten. |
| Corrupt or invalid `metadata.json` | Fails closed with exact JSON/schema diagnostic; `proposal.md` is preserved intact. |
| Symlink inside `.kvist/proposals/` | Refused immediately via `O_NOFOLLOW` / link checks; never followed. |
| Stale revision or wrong digest passed to `accept` / `reject` / `delivery apply` | Refused with Exit Code `5`; displays expected vs. supplied `(revision, digest)`. |
| Target component busy (`TargetBusy` / active run or lock) | Staging/apply refuses without blocking other components; reports live owner lock. |
| Interrupted `delivery apply` | Atomic writes and durable Maerg operation record preserve exact pre/post state; subsequent apply inspects the durable record and routes to `kvist recover` before retrying. |
| Parallel Git branch ID collision (two branches create `RFC-0005`) | Detected by `kvist doctor` / `kvist proposal list`; resolved explicitly via `kvist proposal renumber` on unaccepted draft. |
| Baseline intent changed between proposal acceptance and slice apply | Detected via `baseline_revisions` comparison; requires fresh `preview_delivery` (or proposal revision if assumptions broke). |

---

## 8. Delivery and Verification

Deliver in four phases synchronized with [Krona's decision gates](skott-kvist-mcp.md#delivery-and-decision-gates):

1. **Phase 1 — Canonical store, digest engine, and deterministic CLI (Foundation / Krona Gate 1):**
   - Implement `maerg::forma` canonical store (`.kvist/proposals/RFC-XXXX/{proposal.md, metadata.json}`), canonical digest computation, drift detection, strict state machine, Exit Code `5` mapping, and deterministic `kvist proposal` CLI (`new`, `list`, `show`, `sync`, `import`, `submit`, `review`, `accept`, `reject`, `withdraw`, `supersede`, `close`).
   - Expose read-only `forma.list` and `forma.get` in MCP and Blad preview tabs.
   - Verify: zero writes on read, exact digest determinism, external-edit drift detection, invalid transition refusal, and unchanged component discovery.
2. **Phase 2 — Host-confirmed drafting, review, and project acceptance (Krona Gate 4):**
   - Qualify typed host preparation of drafts, syncs, and reviews, plus
     [Project-Level Acceptance](greenfield-onboarding-and-project-acceptance.md)
     (`kvist project validate|review|accept`).
   - Verify: model tools cannot write or accept directly, edits invalidate prior review/acceptance, and external user edits are never clobbered.
3. **Phase 3 — Typed delivery slices and Sovra coordination (Krona Gate 4):**
   - Implement host-only delivery preview and `kvist proposal delivery
     apply` across all five slice kinds, reusing `NewWorkPlan` and the
     existing Maerg queue and transaction interfaces.
   - Verify: rejected/stale slices, baseline drift, `TargetBusy`, live/fenced retirement refusal, interrupted-apply recovery, and single-application Sovra handoff.
4. **Phase 4 — Multi-component orchestration and greenfield end-to-end (Krona Gates 4 & 5):**
   - Deliver guarded multi-component DAG sequencing, Rust greenfield bootstrap flow, and superseding/withdrawal rehearsal.
   - Verify: safe partial interruption where unaffected peer components continue, full greenfield Rust workspace creation from an empty directory to passing sandboxed tests, and immutable archival on `delivered`.
