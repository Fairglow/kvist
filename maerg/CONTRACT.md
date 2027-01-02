<!-- kvist-contract-version: 1 -->

# Kvist Maerg Contract

This contract is the normative boundary that consumers and external tools rely on.
Internal implementation choices are excluded. This document is authoritative
for the CLI surface, subsystems, protocols, and behavioral semantics of `maerg`.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Boundary and ownership

- **Component Name**: `maerg` (`kvist-maerg` package).
- **Binary Produced**: `kvist` (unified binary hosting Krona, Bark, Sovra, Forma, and Blad).
- **Owned Subsystems**:
  - **Krona (`kvist`)**: Primary multi-tab conversational workspace TUI.
  - **Bark (`kvist bark`)**: Deterministic CLI shell.
  - **Sovra**: Decision engine subsystem handling paused tasks, comparative
    options, and deterministic scheduling.
  - **Forma**: Proposal lifecycle subsystem handling architectural changes via
    `.kvist/proposals/`.
  - **Blad Integration**: Terminal rendering of Markdown, code, diffs, and logs
    with no vertical scrollbar.
  - **XDG Configuration**: 5-file hierarchy loader and resolver.
  - **Runtime State Routing**: Scope-aware router directing state to
    `<project>/.kvist/` or XDG Base Directories.
  - **Role Orchestrator**: Enforcing `navigator`, `developer`, `architect`,
    and `security-reviewer` constraints.
- **Owned Filesystem State**:
  - In-project: `<project>/kvist.toml`, `<project>/.kvist/config.toml`,
    `<project>/.kvist/logs/`, `<project>/.kvist/sessions/`,
    `<project>/.kvist/transcripts/`, `<project>/.kvist/proposals/`.
  - Standalone: `$XDG_CONFIG_HOME/kvist/`, `$XDG_STATE_HOME/kvist/`,
    `$XDG_DATA_HOME/kvist/`, `$XDG_CACHE_HOME/kvist/`, and `/etc/kvist/`.
- **Explicit Non-Ownership**:
  - Model provider transports and wire protocols (owned by `sav`).
  - Low-level Linux container namespaces and Bubblewrap sandbox enforcement (owned by `galla`).
  - Standalone multi-turn agent protocol primitives (owned by `skott`).
  - Common data primitives and cache storage layouts (owned by `roetter`).

## Provided interfaces

See the [Maerg Rust API](../target/doc/maerg/index.html) for exported types
and signatures. Use `cli::execute` for command dispatch without spawning
another Kvist process. Use project inspection to locate the component and
the task entry points to advance it; parsing a queue or inspecting a dry run
does not authorize effects or complete verification. The shell and MCP
surfaces below describe the same authority boundaries for operators and tools.

### Primary User Interfaces

1. **`kvist` (Krona Workspace TUI)**:
   - On a terminal, bare `kvist` opens the multi-tab conversation only after a
     configured native agent passes a bounded synthetic readiness check. The
     check may load the displayed model but sends no user prompt or project data.
     Krona prefers `[roles.navigator]`, then `[roles.krona-fallback]`, then
     the sole remaining enabled native profile or the unique match for an
     already-loaded model. If still ambiguous, select one before opening.
     If no profile is usable,
     use `kvist agent list` or `kvist agent setup`, direct commands, or
     `kvist bark`. Selection does not modify the registry or bind a role.
   - Tabs provide project and task status, retained run observation, Blad
     workflow-document views, Sovra and Forma inspection, and `navigator`
     conversation. The trusted panel can apply an existing exact paused-task
     plan without starting a run or committing.
   - The composer accepts free text, not commands. `Ctrl+B` opens or focuses
     the workspace's native Bark session. The shared picker and scoped
     document requests open read-only Blad views; opening a retained session
     never acquires a live session. Only a native exclusive operation takes
     the foreground terminal. Reopening a workspace at the same checkout
     restores bounded history, not an approval, draft, grant or inference.
   - Non-interactive invocation (`!isatty(1)`) outputs finite project status overview.
   - Terminal input and output are both required. Explicit `--json` or
     `--format` without a command also produces the finite overview (help
     outside a project). The [private MCP contract](../docs/krona-mcp.md) describes
     the read-only tools available to the navigator.
   - A free-text request to perform an action (for example, “accept the
     changes for the stale components”) authorizes the required public
     Kvist effects without a second Krona approval. A request to inspect or
     preview does not authorize applying anything. Krona uses generated
     hashes or receipt IDs directly as needed; the operator need not copy
     them. Commands default
     to the pinned project root, or the launch directory outside a
     project. Command path arguments stay within that scope. A command's
     own validation, sandbox policy, and exact revision checks still apply.
     Waivers require an operator-supplied rationale. Native interactive input
     is handled by the operator, never by the model. An explicit request to
     dismiss an identified paused decision needs no reason or second approval:
     Bark binds its preview to the exact apply for that task. This returns the
     task to pending without running or cancelling it; a preview alone does
     not change the task. The navigator stops
     before dispatch. Bark owns the admitted lane and exact command output;
     Krona interprets correlated JSON at the declared result boundary. An
     options result provides the catalog's IDs, titles, trade-offs and
     recommendations, marked if excerpted; the complete response stays in Bark.
     If the navigator cannot receive an entire payload, it still receives the
     command's disposition and an explicit omission. Payload size alone does
     not change the command outcome or prevent a native approval binding.
     Bark does not present Skott's agent details.
     The private handoff journal distinguishes unknown from failed outcomes
     and cannot itself authorize replay. No arbitrary shell, executable or
     project write tool is available.

2. **`kvist bark [PROJECT_DIR]` (Bark Deterministic CLI Shell)**:
   - Focuses `F2` (Bark) in the same terminal workspace where bare `kvist`
     focuses `F1` (Krona). Neither fixed tab can close or move, and
     Skott and document tabs use `F3` onward. Bark starts without checking
     a model. If entered from Bark, an uninitialized Krona tab offers an
     explicit readiness check before displaying its composer.
     `kvist shell [PROJECT_DIR]` is an alias. Both require terminal input
     and output and exit to the caller on normal close.
   - Accepts the same subcommands, arguments, and flags as direct invocation,
     with or without the leading `kvist`. Execution and approval semantics
     are shared; the shell hosts the editor, completion and session display.
     `cd [COMPONENT_DIR|-]` changes the shell session's effective working
     directory (`cd` or `cd -` returns to the project root); direct invocation
     validates and reports the target without changing the caller's directory.
     `exit` (alias `quit`) ends the current session.
   - Both Bark hosts display the structured command response through Blad in
     the operator's selected output format — JSON, YAML (the default), or
     Markdown — including when `--json` is supplied in the shell (the shell
     is a presenter, not a format consumer). The selection is stored in
     `[output]` in `kvist.toml`, changeable from Bark's Esc menu (Output format)
     or `kvist format set`; an explicit `--format` or `KVIST_FORMAT`
     overrides it for one command. In YAML, Blad applies Markdown to prose
     fields such as `message`, `report`, and `hint`, and — when the stored
     `yaml_markdown_multiline` preference is on (the default) — to
     multi-line string values, not to identifiers, paths, commands, or raw
     logs. Rendered output is a terminal view, not an export. Run
     `kvist --json COMMAND` directly for compact JSON (NDJSON for `prompt`).
     Diagnostics and prompts are separate from result stdout. Direct invocations
     always emit the canonical JSON value; rendering is the caller's job.
     Completion scripts keep their native representation.
     Krona-delegated responses ignore these interactive preferences and are
     presented in Bark as JSON by default or explicit `--format yaml`; Markdown
     is not accepted for those commands. Krona always receives JSON.
     Diagnostics remain on stderr and are displayed as logs. Task-run
     diagnostics bracket each run with a start line and an end line carrying
     the outcome (success, failed, cancelled, awaiting decision, or
     deferred), the elapsed time, and, on failure, the phase that failed;
     verification stages announce start and end with test counts, and the
     handoff to Skott is stated. When stderr is a terminal, verification
     stage output is followed verbatim as it is produced and then collapsed
     into the stage summary; the bounded capture and retained evidence are
     unchanged. Diagnostics carry no hand-added blank lines.
   - Commands that explicitly launch another terminal UI (such as `shell` or
     `prompt --allow-host-execution`) and external prompt editors use the
     foreground terminal, not the structured transcript.

### Core Command Set

- **`kvist init [PROJECT_DIR]`**: Creates root artifacts (`VISION.md`,
  `ARCHITECTURE.md`, `ROOT_CONTRACT.md`, `kvist.toml`) without overwriting existing files.
- **`kvist status [COMPONENT_DIR] [--project DIR] [--details] [--verbose] [--only-documents] [--only-impls] [--unfinished]`**:
  Always emits one compact JSON line: a lean overview (one row per
  component with task counts, the next task, and short blocker
  labels). Bark renders the same value as YAML or Markdown; the CLI
  itself never renders. There is no `overview` or `text` format. A second
  positional (`kvist status COMPONENT TASK`) inspects one task.
  `--verbose` adds the exhaustive artifact, hold, and checkpoint
  `detail` record. Issues include commands for further inspection.
  Queue dependency readiness is distinct from dispatch admission;
  deferred checkpoints alone do not prevent dispatch. Intent-document
  validity belongs to `validate`, detailed diagnostics to `doctor`.
  Aggregate project health can report a defective component without preventing
  `next` from naming eligible work in other components.
- **`kvist tree [PROJECT_DIR]`**: Renders the hierarchical component tree.
- **`kvist doctor [PROJECT_DIR] [--component COMPONENT_DIR]`**: Read-only
  operational diagnostics, including full blocker evidence and recovery guidance.
- **`kvist verify [PROJECT_DIR] [--fix] [--commit] [--tests unit|integration|both]`**:
  On Cargo workspaces, enforces formatting and reports format, lint, build,
  and selected tests; `--fix` also attempts Clippy suggestions. Other
  projects report their native offline or approved root test command and
  require `--tests both` when that command cannot split the suites.
  `--fix` (alias `--cross-component`) can send remaining observed failures
  to the native Developer. Repair can read project inputs across components
  and propose source-only replacements and additions, including test and
  benchmark code. Private runtime data and credentials are not model inputs.
  Non-source fixtures, intent, workflow state and dependency changes are out
  of scope; escalation is guidance only. An unsuccessful repair does not
  hide diagnostics or stop subsequent checks. `--commit` verifies the
  exact Git tree with the same checks, without fixes, before publishing the
  repair commit. It does not approve work, run the CI matrix, or push.
- **`kvist validate [PROJECT_DIR] [--component COMPONENT_DIR]`**: Read-only
  validation report for project artifacts, adjacent component artifacts and
  accepted intent in scope. `.` selects the root component with `--component`.
  Unfinished or paused tasks are not artifact defects. Known tracking problems
  are reported; when tracking cannot be checked, the report says so and does not
  attest to it. When validation finds issues, exit 1 and write the full report
  to stderr (compact JSON with global `--json`).
- **`kvist tasks [COMPONENT_DIR] [--all] [--status STATUS]`**: Lists ready
  tasks in queue order by default, with the total task count. `--all` includes
  all current task phases; `--status` restricts the listing to that durable
  status. Defaults to the current component; from the project root, it
  lists the root component if present, or groups tasks by component
  otherwise. `--json` returns the same selection as structured data.
- **`kvist recover --all [--approve SHA256] [--yes]`**: Previews batch
  recovery across the project under one exact approval. It may finish an
  already-prepared checkpoint or archive an authenticated, reconciled run,
  and it returns every unfinished task in each affected component to
  `pending` (ready) without accepting results, rolling back files, or
  starting work. Stale component operation locks (dead owners) are released
  automatically as part of the preview; live locks are never touched and are
  reported under "Needs separate recovery". It never runs or accepts tasks,
  dismisses decisions, or manipulates shelves. Runs or tasks that need
  explicit archive, keep-work, or other reconciliation, and components that
  cannot be inspected, are listed with their scoped recovery guidance and
  are not changed. The preview itself changes nothing: in an interactive
  terminal a y/N question confirms the shown plan, `--yes` approves the
  just-shown plan without asking (it revalidates the plan before writing),
  and `--approve SHA256` applies the exact displayed preview; without any of
  them, non-interactive invocations return the preview only. Changed plans
  require a fresh preview; independently locked component operations that
  fail during apply are reported as incomplete. The scoped task recovery
  (`kvist recover COMPONENT task [--all]`) supports the same confirmation.
- **`kvist repair [PROJECT_DIR] [--dry-run]`**: Repairs managed artifacts with
  backups, preserving every queue entry. Repairs that require human judgment
  are previewed for exact approval.
- **`kvist component new <COMPONENT_DIR>`**: Scaffolds compliant `REQUIREMENTS.md`,
  `CONTRACT.md`, and `DESIGN.md` templates.
- **`kvist component validate [COMPONENT_DIR]`**: Structurally validates component
  intent documents against required section schemas.
- **`kvist component accept [COMPONENT_DIR] [--commit]`**: Structurally validates
  and records local intent and parent contract revisions as the new baseline.
  Unrelated component defects do not fence acceptance. When several components
  are named, each is attempted in order unless a commit requires recovery.
  The result reports each outcome; a failing exit does not roll back earlier
  acceptances.
  Acceptance is independent of unresolved task attempts: it stays possible
  while attempts are outstanding, so a stale component with an unresolved
  attempt can be accepted and its tasks recovered in either order. Only an
  interrupted bulk-retry or pending decision transaction fences it.
- **`kvist task next [COMPONENT_DIR]`**: Selects the next dependency-ready task
  not held by task or checkpoint admission, without changing state. An
  unrelated blocked task does not by itself make the component ineligible.
- **`kvist task transition [COMPONENT_DIR] <TASK_ID> <STATUS>`**: Records a verified
  state transition with append-only attempt evidence.
- **`kvist task run [COMPONENT_DIR [TASK_ID]]`**: Executes ready tasks under
  Bubblewrap sandbox supervision via `galla`. For continuous and public
  delivery-task runs, `[task_run].commit` selects `item` (default; all phases
  of one delivery task), `task` (each phase), `component` (full queue), or
  `manual` (no automatic commit). Checkpoints are local and unaccepted.
  This policy also applies after a task is recovered or retried. An approved
  `recover COMPONENT run --keep-work` preserves the files and queue and brings
  the reviewed worktree changes into the replacement run's next applicable
  checkpoint without a second recovery approval. If those changes cannot be
  assigned to one checkpoint group, they checkpoint at component completion.
  Overlapping staging must still be resolved; unrelated staging is preserved.
  In a locked Rust project, a
  verification prerequisite failure stops the workspace run before model
  dispatch or queue transitions. Status, doctor, and workspace entry display
  known blockers without preventing inspection or repair. A noncanonical
  Cargo source may require a separate offline check under the approved policy
  at dispatch. In Bark or a direct CLI invocation with terminal input
  and output, a run with work to dispatch offers one explicit, default-no
  confirmation for a missing or stale execution approval. Consent persists
  only the displayed project/worktree policy revision and resumes the same
  run. Invalid approval records, non-interactive/JSON runs, and changes
  detected after dispatch never trigger interactive renewal. A dependency
  proposal that cannot be provisioned blocks the requesting task with guidance
  while continuous runs continue independent work after safe reconciliation.
  An invalid public-contract test-writer request is reported before model
  execution and leaves the task pending. A confirmed local rejection at
  dispatch also leaves the task pending if no authoring write ran. A project
  run skips the affected component and continues eligible peers; uncertain
  effects and runner integrity failures still stop the run.
  Bounded protected authoring leaves time for verification. If verification
  passes but the task deadline expires before publishing completion, the task
  is blocked without discarding its changes. Continuous runs continue
  independent work after safe reconciliation. Explicit recovery to pending
  allows a verification-only retry under the current approved policy and
  original run mode; the earlier pass never substitutes for a fresh run.
  `status` and run admission report stale verification handoffs in the
  shared checkout, including those behind prerequisites. Once project policy
  is approved, the requested run is sufficient consent for fresh verification
  after policy or lockfile changes. With other checkout changes, the retained
  files must still match, the task must pin named regressions, and retained
  public-contract assertions must not change. No authoring replay, old result
  reuse, or detached shelf reconciliation is implied. A hold names the changed
  inputs and the recovery action; independent work may proceed.
  A declared authoring input that cannot be read leaves the phase pending
  before it creates an attempt. The diagnostic names the input to provide
  or the task declaration to correct.
  For protected Rust implementation and white-box tasks with named regressions,
  a developer may submit `report_result` with an empty `evidence` array after
  inspecting existing source or tests without making any writes. Kvist
  verifies the unchanged inputs with the approved checks and exact named cases; the report
  is not proof of success and does not skip independent phases. A failing
  check supplies bounded actual diagnostics to repair; a clean stalled repair
  can refer that failure to the architect without granting it execution tools.
  When guided authoring repeatedly makes no confirmed change, or requests
  missing information before writing, a safely reconciled attempt returns to
  `pending`. Kvist automatically asks the configured architect for a scoped
  handoff, then retries the same phase with ordered, actionable steps and
  examples. No queue definition, dependency, scope, or success criterion is
  changed. The phase's normal checks still gate completion. Unavailable
  guidance or another stall leaves the phase pending for a later run;
  independent ready work remains eligible. Changes requiring a product
  decision or separately scheduled work still use the existing approval paths.
  Broker tools accept `/workspace/component/...` as an alternate spelling
  for the same authorized component-relative location. This does not expose
  host paths, protected writes, or traversal. Exact selected artifact aliases
  remain available to `read_file`. Implementation and white-box test sessions
  also receive a read-only `/workspace/dependencies` view of the selected
  offline language's materialized package sources. The initial system
  instructions identify the available locations. Use `list_files` on that
  root, then use `list_files`, `read_file`, or `search_files` on the returned
  paths. These are broker aliases, not host filesystem paths. Source-blind
  sessions do not receive the view. A successful inspection replenishes the
  consecutive malformed-read allowance; rejected batches still execute no
  sibling writes.
  Source-aware reviewers can list, read and search the complete in-scope
  source and locally provisioned locked dependencies through read-only
  inspections. They cannot edit or execute anything. Independent Rust reviews
  receive the relevant named cases and current passing verifier receipts,
  including cases from other completed deliveries that cover the same clauses.
  A receipt identifies the package,
  manifest, test target and entry file, exact case, reviewed snapshot, command,
  and component-relative verification log. Historical results identify any
  differing tracked input scopes and cannot override a current receipt. If
  required evidence cannot be collected, the phase is held for verification,
  not queued for arbitration. Compliance comparison receives the linked
  clauses and remains source-blind.
  Protected Rust verification runs portable checks inside Galla with a fixed
  test `PATH`. Missing required runtime utilities are reported before model
  dispatch. Checks that launch real Galla run separately on an outer Linux
  host; a refused nested launch is not passing evidence. Failed-suite evidence
  leads with bounded case and assertion details that the repair agent can
  search with `read_file`.
  Verification is scoped to the active component: checks run with the
  component as working directory and only the component's dependency
  closure is mounted, and a task is never held back by a failure located
  outside its approved write scope. A pre-inference baseline failure
  outside the write scope defers the task before authoring; a
  post-authoring failure outside the write scope pauses verification for
  recovery instead of consuming repair rounds. A component whose inputs
  are unchanged reuses its last successful verification; any change to a
  tracked input invalidates the record and verification runs again.
  Integration across components is Kvist's responsibility, not a task's:
  after a project-wide drain, one whole-workspace integration check runs
  (unless `[task_run] integration = false`) and its result is reported
  without blocking completed tasks. A task is only ever responsible for
  the tests of what it can modify.
- **`kvist recover COMPONENT contract TASK_ID --reason REASON [--approve SHA256]`**:
  Previews a corrected public-contract suite for a reconciled failed phase in
  a shared checkout. Review the original failure and fixture diff without
  weakening the promised assertions. The reason must be a nonblank single
  line of at most 512 bytes. Approval records the exact old and new suite
  digests and rationale without changing the task, tests, or Git. If blocked,
  recover the task to pending separately. Retry under current execution
  approval: Kvist reruns verification, including the named cases, without
  authoring. A new assertion failure holds the task again. An unchanged
  suite still requires a linked implementation correction. This command
  cannot reconcile a detached shelf.
  For detached runs, correct the fixture independently without weakening the
  published assertions, commit it to the publishing branch, and use
  `kvist task run COMPONENT TASK_ID`. Selecting that item consents to fresh
  verification of the committed correction; there is no second fixture
  approval. Bulk runs hold the test and report the selected-run command.
  The correction does not authorize model edits, waive checks, or accept
  work. The usual execution-policy and task-state requirements still apply.
- **`kvist toolchain [PROJECT_DIR]`**: Explicit host provisioning for the
  selected Rust installation and its quality components. Refreshes the local
  Cargo identity record; does not update an installed channel implicitly.
  After fixing a mid-attempt readiness blocker, use the displayed recovery
  and task run commands. Unchanged, retained authoring resumes at
  verification in the original run mode and remains subject to ordinary
  completion and approval gates. Explicitly finalizing the paused attempt
  with `reset` discards the verification-only handoff, not its retained files.
- **`kvist task approve-policy [PROJECT_DIR]`**: Computes and signs HMAC-SHA256
  attestation over effective sandbox, test, and role execution policies.
- **`kvist prompt [PROMPT]`**: Runs supervised single- or multi-turn agent interactions.
- **`kvist view <PATH>`**: Invokes embedded Blad to inspect Markdown, source code,
  diffs, or tool outputs without a vertical scrollbar.

### Detached task shelves (RFC-0001 delivery target)

Set `detached_shelves = true` in `[task_run]` of `kvist.toml` to opt in on
projects selecting `[vcs] kind = "git"` and `commit = "item"`. This defaults
to false and enabling it requires a new execution-policy approval. Finish
retained shared-checkout work under its original policy before switching.
Other commit frequencies use the shared checkout without requiring changes
to the detached settings or any shelf cleanup.

Automatic detached item checkpoints use committed inputs
from the selected local target, not dirty files from the publishing checkout.
Under approved detached execution, a run checkpoints accepted component queue
metadata when the task definitions and controlled inputs are already committed.
The local checkpoint uses the committed task records, not live phase state;
it never absorbs staged queue changes. If other required inputs are not
committed, the run reports that limitation. This
mode applies to continuous and explicitly selected delivery-task runs only,
not standalone phases or retained runs started in the shared checkout.

Set `require_clean_checkout = true` in `[task_run]` to require a clean
publishing checkout before detached dispatch. This separately approval-bound
setting is inactive for other execution modes. Staged changes, unignored new files, and
modifications or deletions of tracked files block dispatch anywhere in the
project. The only exception is an unstaged content edit to an existing
component `TODOS.yaml`; it does not waive committed-input checks. Status
reports the checkout hold when there is ready work. Kvist asks the operator
to review, commit, or set aside unexpected files and does not move or delete
them. Explicit standalone phase runs cannot fall back to the shared checkout
under this policy. `kvist recover COMPONENT run --archive` can close a
reconciled retained shared run against this clean baseline, leaving ignored
review evidence and unstaged queue edits untouched.

The canonical queue and decision actions remain in the original project.
Private snapshots are not listed in status and have no operator commands.
Only task prerequisites, current policy, and the actual publishing checkout
can restrict dispatch or publication.
Kvist reports whether a pending deferral stopped before model inference or
followed a durably reconciled attempt. A reconciled deferred attempt retains
its evidence without completing its phase.

A matching snapshot can resume automatically. A proven disjoint advance of
the same target can reuse it only after fresh verification and review.
Unpublished snapshots may expire under ordinary Git garbage collection.
Kvist creates no durable refs for them. If a snapshot cannot be restored
or reverified, Kvist drops it and reruns the unpublished phases when eligible,
without clearing real blockers or decisions, losing attempt evidence, or
waiving verification or execution approval.

An item releases its dependants only after its validated delta has been
published and the queue reconciled. Publication is local: it does not push,
accept the work, use the stash stack, or include unrelated staged or unstaged
work. For replaced files, including the live queue, publication and recovery
preserve canonical ownership, permissions and POSIX access ACLs, except that
an authorized Git executable-bit change affects the owner's execute bit.
New files are owner-only. An interrupted landing is reconciled automatically
when its exact state can be proven. Conflicts do not authorize an overwrite
or a commit of unverified files. Successfully published work is not affected
by retirement of its private workspace.

### Sovra Decision Interface

- **`kvist decision <COMPONENT_DIR> show`**: Displays the active blocker or pause
  state and any current numbered responses without inference. For a
  single paused task, `details.brief` carries the saved brief —
  `{"saved": true, "task_id": ..., "title": ..., "text": ...}` —
  assembled from the task record (title, phase, state, pause reason,
  description, context, purpose, expected outcome, requirement
  locators, regression tests) with no model access. The `saved:
  true` marker identifies it as the persisted brief; the same text
  is rendered as the `## Saved brief` section of the human message.
  The brief is derived from the queue, so it is always current
  when inputs change. Tasks that are not paused expose no brief.
- **`kvist decision <COMPONENT_DIR> options`**: Displays current comparative
  options or generates them for the current pause when needed.
- **`kvist decision <COMPONENT_DIR> discuss <MESSAGE>`**: Appends operator guidance
  and deliberation to the decision thread.
- **`kvist decision <COMPONENT_DIR> plan [--option ID | --guidance TEXT]`**: Stages a
  frozen, hash-bound action plan modifying intent documents or queues.
- **`kvist decision <COMPONENT_DIR> actions`**: Lists only current choices and
  exact approvals with stable decision numbers. Retained history is not offered
  for selection.
- **`kvist decision <COMPONENT_DIR> do <NUMBER>`**: Invokes the exact current
  choice or approval. If inputs changed since display, it refuses without
  substituting a different action.
- **`kvist decision <COMPONENT_DIR> apply <PLAN_ID> --approve <SHA256>`**: Explicit
  hash-verified plan application interface.

### Forma Proposal Interface

- **`kvist proposal new <TITLE> [--kind <KIND>] [--target <COMP>...] [--id <RFC-NNNN>]`**:
  Initializes a new proposal directory at `.kvist/proposals/RFC-XXXX/` with
  `proposal.md` and `metadata.json` (`schema_version: 1`, `status: "draft"`).
- **`kvist proposal list [--status <STATUS>] [--component <COMP>] [--all]`**:
  Displays proposals (active by default; `--all` includes terminal states) with
  live `proposal.md` hash-drift flags.
- **`kvist proposal show <ID>`**: Renders the complete proposal narrative,
  typed metadata, live drift status, review receipts, disposition, and delivery
  slices.
- **`kvist proposal sync <ID> [--title <T>] [--target <COMP>...]`**: Reconciles
  external human edits to `proposal.md` into a new `user`-authored revision,
  recomputing canonical digests and invalidating prior review/acceptance.
- **`kvist proposal import <FILE> [--into <ID> | --title <T> --kind <K> --target <C>...]`**:
  Adopts an external Markdown file as a new proposal or new revision without
  modifying the source file.
- **`kvist proposal submit <ID>`**: Freezes a zero-drift draft (`draft` ->
  `in_review`) for advisory review.
- **`kvist proposal review <ID> --role <architect|security-reviewer|operator> [--verdict <V>] [--findings <N>]`**:
  Records a structured advisory review receipt bound to `(revision, digest)` in
  `metadata.json`.
- **`kvist proposal accept <ID> --revision <R> --digest <SHA256> --rationale <TEXT>`**:
  Operator-only command transitioning a zero-drift `in_review` proposal to
  `accepted` for direction approval without mutating component intent or queues.
- **`kvist proposal reject <ID> --revision <R> --digest <SHA256> --rationale <TEXT>`**:
  Operator-only command rejecting a proposal direction (immutable archive).
- **`kvist proposal withdraw <ID> --rationale <TEXT>`**,
  **`kvist proposal supersede <ID> --by <RFC-YYYY> --rationale <TEXT>`**, and
  **`kvist proposal close <ID> --summary <TEXT>`**: Operator-only terminal
  lifecycle transitions.

### Agent and Role Management

- **`kvist agent setup`**: Discovers local and remote model endpoints and saves
  profiles into `providers.toml`.
- **`kvist agent list`**: Displays configured provider profiles and role bindings.
- **`kvist agent role [list]`**: Displays current bindings for `navigator`,
  `developer`, `architect`, and `security-reviewer`.
- **`kvist agent role set <ROLE> <PROFILE> [--thinking-effort EFFORT]`**: Binds an
  abstract role to a provider profile.

## Required interfaces

1. **`kvist-roetter` (`roetter`)**:
   - Filesystem abstractions, link checks, path canonicalization.
   - Cache descriptors, lockfile hashing, cryptographic utilities.
2. **`kvist-sav` (`sav`)**:
   - Provider profile registry (`providers.toml`).
   - Direct loopback inference transports (Ollama, llama-server).
   - Account-aware ACP catalogs for Gemini and Copilot.
   - Host process supervision and token streaming.
3. **`kvist-skott` (`skott`)**:
   - Multi-turn conversational session engine.
   - Reedline terminal prompt handling and tool invocation broker.
4. **`kvist-blad` (`blad`)**:
   - Polyglot terminal renderer with Syntect syntax highlighting.
   - Line-wrapping and soft-wrap engines with zero vertical scrollbars.
5. **`kvist-galla` (`galla`)**:
   - Version 1 sandbox execution protocol (`--kvist-sandbox-probe-v1` and `--kvist-sandbox-request-v1`).
   - Bubblewrap namespace isolation, read-only mounts, network denial.
6. **Operating System (Linux)**:
   - POSIX signals (`SIGWINCH`, `SIGINT`, `SIGTERM`), standard file descriptors,
     `/proc` filesystem, and anonymous pipes.

## Data and schemas

Protected Rust verification makes the selected component's local
`REQUIREMENTS.md` and `CONTRACT.md` available read-only beside its manifest
when present, so tests can verify published promises against package metadata.
This does not add either file to authoring build inputs or expose peers' intent.

### 1. 5-File Configuration Hierarchy

1. **`providers.toml`** (System `/etc/kvist/providers.toml` or User `$XDG_CONFIG_HOME/kvist/providers.toml`):

   ```toml
   schema_version = 1

   [profiles.local-qwen-coder.backend]
   kind = "native"
   provider = "ollama"
   base_url = "http://127.0.0.1:11434"
   model = "qwen2.5-coder:32b"

   [roles.navigator]
   profile = "local-qwen-coder"
   ```

   An optional `[roles.krona-fallback]` table in the same format names a
   fallback profile. Krona only uses enabled native profiles. Reusing an
   existing profile never inherits a task role or its permissions.

2. **`config.toml`** (System `/etc/kvist/config.toml` or User `$XDG_CONFIG_HOME/kvist/config.toml`):

   ```toml
   schema_version = 1
   theme = "default-dark"
   editor = "hx"

   [defaults.roles]
   developer = "local-qwen-coder"
   architect = "local-qwen-coder"
   security-reviewer = "local-qwen-coder"
   ```

3. **`kvist.toml`** (Project Root):

   ```toml
   schema_version = 1
   component_root = "src"

   [agent.roles.developer]
   profile = "local-qwen-coder"
   timeout_seconds = 7200
   max_output_bytes = 16777216

   [sandbox]
   runner = "/home/stefan/.kvist/bin/galla"
   backend = "/usr/bin/bwrap"
   network = "deny"
   ```

4. **`.kvist/config.toml`** (Project-Local Override, gitignored):

   ```toml
   [agent.roles.developer]
   profile = "local-fast-coder"
   ```

5. **`themes/<name>.toml`** (System `/etc/kvist/themes/` or User `$XDG_CONFIG_HOME/kvist/themes/`):
   ```toml
   name = "nordic"
   background = "#2e3440"
   foreground = "#d8dee9"
   accent = "#88c0d0"
   ```

### 2. Forma Proposal Metadata (`.kvist/proposals/RFC-XXXX/metadata.json`)

Status, revisions, digests, reviews, dispositions, and delivery slices live
exclusively in `metadata.json` (`schema_version: 1`); `proposal.md` holds pure
CommonMark narrative with no authoritative status frontmatter.

```json
{
  "schema_version": 1,
  "proposal_id": "RFC-0001",
  "revision": 1,
  "digest": "sha256:...",
  "content_sha256": "sha256:...",
  "title": "Unified Language Cache Topology",
  "kind": "direction_change",
  "target_components": ["maerg"],
  "provenance": "user",
  "status": "accepted",
  "created_at": "2026-12-04T10:00:00Z",
  "updated_at": "2026-12-04T12:00:00Z",
  "review_receipts": [
    {
      "review_id": "rev-0001",
      "revision": 1,
      "digest": "sha256:...",
      "role": "architect",
      "reviewer": "operator",
      "verdict": "ready",
      "findings_count": 0,
      "receipt_digest": "sha256:...",
      "reviewed_at": "2026-12-04T11:00:00Z"
    }
  ],
  "disposition": {
    "decision": "accepted",
    "revision": 1,
    "digest": "sha256:...",
    "rationale": "Approved direction for unified cache topology.",
    "decided_by": "operator",
    "decided_at": "2026-12-04T12:00:00Z"
  },
  "delivery_slices": []
}
```

### 3. Task Queue Schema (`TODOS.yaml`)

```yaml
schema_version: 1
tasks:
  - id: "T-001"
    title: "Implement Sovra option generator"
    status: "completed" # planned | ready | in-progress | awaiting-decision | completed | abandoned
    dependencies: []
    requirements:
      - "REQ-SOVRA-DECISION-ENGINE"
    attempts:
      - attempt: 1
        timestamp: "2025-03-01T10:00:00Z"
        role: "developer"
        profile: "local-qwen-coder"
        exit_code: 0
        log_digest: "9f83c1..."
```

## Behavioral guarantees

Attention briefs summarize retained evidence and point to its authoritative
location. Failure to write an advisory brief does not change an already
reconciled task outcome.

Native Cargo verification uses the approved time and output policy and
does not impose a per-file size limit on writable build and test storage.
Maerg reports a shared verification lane failure before developer
dispatch without treating an ordinary assertion failure as a lane outage.

1. **Deterministic Execution**:
   - Given identical project artifacts, configuration, and runner digests, Bark
     dispatches commands deterministically without environmental leakage.
   - Sovra generates stable, reproducible option numbers and action plans.
2. **Scope-Aware Isolation**:
   - Within project bounds, runtime state is contained strictly under `<project>/.kvist/`.
   - Standalone runs NEVER create `.kvist/` directories in working directories;
     state routes strictly to `$XDG_STATE_HOME`, `$XDG_DATA_HOME`, and `$XDG_CACHE_HOME`.
3. **Fail-Closed Sandbox Policy**:
   - Missing, unconfigured, or altered sandbox runners (`galla`) or backends
     (`bwrap`) halt task execution immediately prior to any queue state transition.
   - Invalidation of HMAC-SHA256 policy approval refuses `task run` execution.
4. **Non-Clobbering Mutations**:
   - File generation (`init`, `component new`, `proposal new`, `repair`) uses
     temporary files with atomic renames. Existing user content is never silently
     overwritten.
5. **No Vertical Scrollbar Invariant**:
   - All Blad viewer presentations in Krona, Bark, and CLI view operations
     reflow text and wrap lines to fit terminal dimensions with no vertical
     scrollbar.

## Errors and failure semantics

1. **Exit Code Conventions**:
   - `0`: Success.
   - `1`: General command error, validation failure, or uninitialized workspace.
   - `2`: Configuration error, invalid 5-file hierarchy, or syntax error.
   - `3`: Policy approval error, tampered binary, or missing sandbox backend.
   - `4`: Sovra decision blocker, pending operator resolution.
   - `5`: Forma governance violation, unaccepted RFC for contract changes.
2. **Recovery Guidance**:
   - `kvist doctor` MUST output deterministic, actionable recovery steps for
     every detected artifact defect (`uninitialized`, `partial`, `invalid`,
     `unsupported-version`).
   - `kvist repair` MUST leave an existing queue untouched unless the entire
     replacement passes native validation and preserves every task's ID,
     delivery identity, kind, dependency edges and verification references.
     Duplicate or unreadable entries MUST NOT be dropped or merged. Reset and
     clean slate MUST NOT replace a populated or unverified queue or move a
     directory containing a queue out of place. Approval and backup do not
     override these safeguards.
3. **Transactional Task Recovery**:
   - Operator-cancelled authoring or verification stops the run and retains
     the task in `in-progress` for explicit recovery, not `blocked`.
     A clean cancellation of a read-only review instead returns it to
     `pending`. If a verification-only handoff has not yet advanced the task
     from `pending`, cancellation leaves that handoff available and changes no
     queue status. Cancellation never restarts work in the same run.
   - If the complete protected Rust authoring sandbox request cannot be
     prepared or validated at startup, the task stays pending and no model
     request is made. A component run stops at that fence; a project run
     reports the skipped component and checks other components independently.
     Dispatch checks the live request again. A rejected projection or request
     returns an initial attempt to pending only if no earlier task effect
     could have written.
   - If a selected contract-test phase has a missing or invalid suite
     registration or entry point, `kvist task run` leaves its status unchanged
     and reports the prerequisite. A scoped run stops; a project run skips
     that component for the pass and checks other components.
   - A confirmed external Rust build failure before authoring defers the
     selected task without agent execution. An external quality failure
     after successful authoring can retain an authenticated verification-only
     handoff, which requires explicit recovery and the original run mode.
4. **Automatic quality repair**:
   - During authoring, Kvist tries `cargo fmt` on Rust format failures and
     offline, locked `cargo clippy --fix` on local Rust lint failures, before
     asking the agent to repair a remaining failure. For Go modules it runs
     `gofmt` on owned Go sources before testing. Read-only retries and review
     phases never apply fixes; independent public-contract writers do not
     receive automated lint edits.
   - Fixes are limited to existing source/test files in the task's approved
     scope. Successful fixes are retained in the attempt and must pass the
     usual verification. Unresolved, safely observed failures block the task
     and its dependents; continuous execution continues independent work.
5. **Model Capacity**:
   - Native authoring and review always query the selected model. Two unavailable
     queries are required before using a configured context hint or, without a
     hint, an explicitly provisional local budget. Invalid metadata, authorization
     failure, and cancellation are not fallback conditions.
   - The navigator is exempt from the 65,536-token minimum. Other roles stop
     on a smaller effective window, including a smaller provider refresh;
     batch scheduling stops and independent tasks are not marked blocked.

## Security and authority

The protected Rust authoring broker exposes declared local dependencies under
`/workspace/dependencies/cargo-local`. Public-contract authors get a separate
read-only `/workspace/dependencies/public-api` HTML view from the selected
workspace snapshot, including the dependency reference. Rust implementation,
test and review tasks can also use this view. The clean-slate observation step
is unchanged. Links to generated source pages do not resolve in this view.

1. **Role Authority Separation**:
   - `navigator`: Read-only project exploration; no write access to code.
   - `developer`: Read-write confined to `<component>/src/` and `<component>/tests/`
     inside a Bubblewrap sandbox with denied network.
   - `architect`: Authoring of Forma proposals; no direct implementation authority.
   - `security-reviewer`: Read-only audit authority; approval verification.
2. **Decoupled Credentials**:
   - Providers own authentication. `providers.toml` describes endpoints,
     profiles, and credential references without storing model secrets.
   - Project repositories (`kvist.toml`) bind only abstract profile names,
     preventing credential leakage into VCS.
3. **Cryptographic Policy Approval**:
   - Execution policy is signed with an HMAC-SHA256 key stored in
     `$XDG_STATE_HOME/kvist/policy.key`.
   - The approval attestation covers: Galla binary hash, Bubblewrap binary hash,
     `ROOT_CONTRACT.md` hash, test commands, and role execution arguments.
   - Any runtime file alteration invalidates approval and refuses execution.

## Compatibility and verification

1. **MSRV and Platform**:
   - Rust 2024 edition, MSRV **1.95**.
   - Linux x86_64 and aarch64.
2. **Contract Conformance Verification**:
   - Conformance is verified by `tests/maerg/contract.rs` and the root test suite.
   - All component documents (`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`)
     MUST pass `kvist component validate`.
3. **Offline Verification Suite**:
   - CI executes tests using `--offline --locked`.
   - Per-language offline execution tests verify that Rust, Go, C/C++, Python,
     and JavaScript verification succeeds without ambient network access.
