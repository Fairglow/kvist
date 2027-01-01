<!-- kvist-implementation-record-version: 1 -->
# Component Implementation Record

## Observed public contract

# Source-Only Observation Report

## Evidence supplied
- Coverage metadata states 241 source files in the snapshot, but only a prioritized path map is provided and says exact lines are required before source conclusions.
- The path map lists 15 entries, including tests/compliance_review_settings_menu.md, tests/security_audit_settings_menu.md, src/bark/tui/workspace.rs, src/bark/tui/workspace/menu_tests.rs, src/bark/tui/workspace/model_menu_tests.rs, and src/bark/tui/workspace/view.rs. Line counts are provided but not file contents for most paths.
- Two Markdown excerpts were supplied and are byte-limited: tests/compliance_review_settings_menu.md lines 1-38 and tests/security_audit_settings_menu.md lines 1-16.
- Two Rust excerpts were supplied: src/bark/tui/workspace/model_menu_tests.rs lines 89-97 and src/bark/tui/workspace/view.rs lines 605-613.
- Two requested excerpts failed with the supplied message literal not found in this path: src/bark/tui/workspace.rs and src/bark/tui/workspace/menu_tests.rs.

## Verified observations from supplied material
1. The compliance Markdown excerpt describes itself as a source-blind independent compliance record for a settings-menu gate and lists intent artifacts and bounded test evidence it read. This is a documented claim in the excerpt; the listed artifacts were not supplied here.
2. The security Markdown excerpt describes a scope covering untrusted input handling, persistence, and no authority change. Its section 1.1 states model selection is satisfied and describes Page::RoleModel filtering by candidate.enabled and candidate.effective, plus role_arguments using snapshot sources and profile fields to set expected-revision, profile-source, and profile-revision. No implementation source lines were supplied to verify that description.
3. The model_menu_tests.rs excerpt shows a test that opens Page::RoleModel for Role::Architect with global false, obtains the menu, and asserts the selected choice label starts with the settings-a prefix. This verifies the test expectation, not production behavior or a passing result.
4. The view.rs excerpt shows a test named nested_settings_back_restores_parent_cursor_and_command_draft that creates a temporary directory, constructs Workspace, sets a status command input, and opens Page::Root. The excerpt truncates before assertions about back-navigation or draft restoration.

## Suspected but unverified claims
- Model choices are limited to enabled and effective profiles.
- Action::Command arguments are built safely from inspected profile and source data, with revision/source pinning.
- Preferences are persisted atomically and do not clobber unrelated settings.
- The settings menu does not add task or execution authority, and component selection is equivalent to a focus change or cd-like behavior.
- The compliance record is final, independent, and non-self-certified.

## Missing exact checks
- Exact source lines for the implementation modules that create Page::RoleModel choices, filter profiles, construct Action::Command, and define role_arguments. The security excerpt references files such as src/bark/tui/workspace/menus.rs, model_menus.rs, actions.rs, and preferences.rs, but those paths are not in the supplied path map and no excerpts were provided.
- Exact source lines for persistence and storage, including atomic write behavior and isolation of unrelated settings.
- Exact source lines proving no authority change and equivalence to focus or cd semantics.
- Full contents and pass/fail results for tests/compliance_review_settings_menu.md, tests/security_audit_settings_menu.md, src/bark/tui/workspace/model_menu_tests.rs, src/bark/tui/workspace/menu_tests.rs, and src/bark/tui/workspace/view.rs.
- Exact source or test excerpts for src/bark/tui/workspace.rs and src/bark/tui/workspace/menu_tests.rs, because the supplied requests returned literal not found in this path.
- The intent artifacts named in the compliance excerpt: maerg/REQUIREMENTS.md, maerg/CONTRACT.md, maerg/DESIGN.md, ROOT_CONTRACT.md, REVIEW_RUNBOOK.md, maerg/TODOS.yaml, maerg/IMPL.md, and docs/reviews/workspace-settings-observation.md.
- Exact lines for other referenced files not present in the path map, including src/bark/theme.rs, src/bark/tui/storage.rs, src/bark/tui/process.rs, src/bark/tui/editor.rs, src/model_settings/mod.rs, src/model_settings/storage.rs, src/wizard.rs, src/file_io.rs, src/context.rs, and src/cli.rs.

## Discrepancies and limitations
- The security excerpt's method section references implementation files that are not represented in the supplied path map or excerpts.
- The compliance and security excerpts are truncated by byte limits, so later sections and bounded test evidence lists are unavailable.
- The supplied test excerpts show expected assertions and setup, but no execution results are included.
- Source-only evidence cannot establish the intended design or prove compliance; it can only describe the supplied text and the limited Rust test code shown.

## Conclusion
The only directly observed source-level behavior is in two truncated Rust test excerpts. The compliance and security Markdown files contain assertions and method descriptions, but the underlying implementation source, full test files, test results, and intent artifacts are missing. Therefore no verified source compliance conclusion can be drawn from the supplied evidence.

### Source-only observation: role capacity and refocus

`agent::startup::model_context` probes the selected serving model under a
bounded deadline and retries once on unavailable metadata. It prefers a
provider result, then a configured hint, then a provisional local budget.
Non-optional errors stop discovery. `check_capacity` rejects effective windows
below 65,536 tokens, including after refresh. Tool-free review fits evidence
without truncation and refreshes on overflow or after the first response if
startup was unconfirmed. Free-form Skott delegation does not use this path.

`AgentAttempt::record` retains the outcome and reconciles an eligible capacity
rejection to `Pending` with a scheduling-stop error.
`agent::progress::Refocus` restarts the same attempt at most twice, preserving
the selected task and requirement brief with bounded recent read locations and
excerpts. Prior tool proposals are not replayed. These are source observations,
not test results or acceptance.

## Observed requirements and constraints

Only source/test evidence was supplied. This is observation, not acceptance.

## Observed internal design and failure paths

Source evidence digest: sha256:c7fd82a0ef8e27943b103866e9acfb049ec0cf30972767908a55163122fff786

See the independent report for observations and evidence limitations.

### Source-only observation: protected Cargo readiness and refocus

The Cargo projection check in `run_task_under_lock` precedes the transition
and attempt record for implementation and test authoring. Sandbox effect
preparation uses the same selector again. A refusal at dispatch leaves a
tool result marked not executed. The initial attempt returns to pending
only when there are no earlier possible task writes; other failures keep
the normal reconciliation path. The workspace scheduler reports a projection
fence for the affected component and can check other components.

The `agent::progress` refocus handoff includes bounded, redacted read and file
proposal rejection reasons, not the rejected JSON payload. A confirmed
`authoring_file_changed` event includes elapsed seconds from opening the
live run journal. Handoff and write confirmation do not stand in for
verification. These are scoped observations from source and test assertions,
not independent test execution or component acceptance.

### Source-only observation: task-preserving repair

The independent source observer found that `repair_with_options` plans against
captured inputs, requires exact approval where applicable, rechecks inputs,
and creates backups before writing. Its queue guard rejects replacements that
remove tasks or change their identities or references. Queue recovery normalizes
set lists and dependency order and can replace invalid component metadata with
explicitly stale, unaccepted state. Missing dates can be filled without changing
task status; malformed history can instead produce a blocked task with synthetic
dates and no inferred completion (`src/repair.rs`, `src/repair/queue.rs`).

AI recovery stages bounded frozen replacements. Queue drafts are blocked and
stale, with completion and acceptance fields cleared. Storage uses bounded,
no-follow snapshots, retains originals, and records application progress
(`src/repair/ai.rs`, `src/repair/storage.rs`). The observer inspected assertions
for dependency-error refusal, timestamp repair, fenced queues, and applying a
frozen proposal without inference or fabricated completion. This is scoped
source and test observation, not independent test execution or acceptance.

A separate source-blind comparison found no blocking discrepancy in the
supplied evidence. It noted that the observations and targeted regressions do
not separately exercise every comparison field and filesystem variant.

### Source-only observation: Rust verification readiness and handoff

The independent source observer found that `src/rust_readiness.rs` selects
readiness using a root `Cargo.lock`, checks the quality toolchain, and inspects
the native cache catalogue. Noncanonical sources may require offline admission.
The protected path carries the approved execution identities into native
metadata and rechecks the lockfile digest before preparing dependency mounts
(`src/language_vendoring.rs`, `src/vendor_command.rs`, `src/sandbox.rs`).

`src/task_commands/verification_pause.rs` authenticates a paused attempt's task
definition, policy, verification scopes, retained changes, and finalization
requirement. Resume requires pending status, matching inputs, and a present
lockfile. The mid-attempt fixtures cover toolchain drift and lockfile loss,
verify the retained journal and files, and check that authoring executes only
once (`tests/dogfood_boundary/workflow.rs`). The public Rust readiness fixture
checks drift and missing executable prerequisites
(`../tests/maerg/protected_authoring.rs`). These are scoped observations, not
acceptance or exhaustive coverage of interrupted evidence publication.

### Source-only observation: public-contract test writer

The selected writer resolves the registered external suite and validates the
sandbox request after the availability probe, but before model contact, queue
transition, or attempt creation. Workspace runs skip a component whose writer
preflight fails and continue checking other components.

Preflight and dispatch share request construction for `authoring-apply
--flat-suite`. The request omits `PATH` and the Cargo projection, grants write
access only to the suite at `/workspace/component/tests`, mounts context and
the staged intent read-only, and denies networking. Dispatch rebuilds and
validates the request, then rechecks runner and backend identities. Confirmed
local pre-launch failures are recorded as `not_executed`. An uncancelled local
failure returns the attempt to pending and fences the component only if no
earlier effect applied or remains uncertain. Runner or backend integrity
failures do not use that disposition.

The sandbox and effect regressions cover request validation and retained
partial effects. The independent CLI fixtures in
`../tests/maerg/protected_authoring.rs` exercise startup and component fences,
not a successful sandboxed write or actual Bubblewrap enforcement.
A separate source-blind comparison found no behavioral discrepancy within
that evidence; it does not establish full compliance.

### Source-only observation: strict publishing checkout

Continuous runs and detached dispatch reject staged changes, nonignored
untracked files, and tracked-file changes when `require_clean_checkout` is
enabled. Unstaged edits to committed component queues can remain if the file
mode is unchanged. The detached scheduler separately checks whether the queue
is compatible with committed inputs.

Strict `recover run --archive` uses the same gate and binds approval to the
inspected state. It retains the exact ledger bytes before rechecking and
removing the active ledger. It does not rewrite the queue or ignored review
files. A late refusal can retain both ledger copies.

## Task-run narration (REQ-TASK-RUN-NARRATION)

`src/run_reporting.rs` is the single presentation vocabulary for task runs:
start/end boundaries (`▶`/`■` lines with outcome and elapsed time, naming the
failed phase on failure), per-stage verification start/end with test counts
and failing tests, pre-verification start/end, Skott handoff start/end, and
Markdown stage summaries. `src/task_commands/run_reporting.rs` keeps the
continuous runner's `phase`/`reason` helpers and re-exports `task_start`.

The end-of-run outcome is classified from the durable queue record read
after `execute_task_under_lock` returns, not from the prose result: a
successful message can still leave the task pending (deferred) or awaiting a
decision. Verification stage summaries are recorded by the
`run_offline_cargo_quality_checks` record closure into a thread-local
collection and drained into `RunSelectionReport::stage_summaries`, which
`RunSelectionReport::markdown` renders as a `## Verification` list, the
workspace counts as a table, and `mermaid_summary` renders as a
`flowchart LR` of the present queue states. The `--json` task-run path
appends the same stage summaries to the `message` prose field.

Live verification following lives in `src/live_verification.rs`. The
sandbox's `LiveStdoutSink` now carries a `LiveStream` tag and is invoked for
both stdout and stderr chunks as they drain; `LiveVerification` forwards
chunks verbatim to stderr only when stderr is a terminal, and `finish`
collapses the stage into its `■` summary line. The bounded capture is
unchanged, so evidence cannot diverge from live output. All verification
entry points follow live: the Cargo quality-check loop, the Rust baseline
pre-verification build, vendored-language verification, and the generic
approved test command. Diagnostics no longer carry hand-added leading blank
lines (`agent/progress.rs`, `agent/live.rs`), and `bark/response.rs`
`document` no longer pads shell responses with two blank lines.

### Krona launch and inspection (scoped source-only observation)

`src/lib.rs` dispatches the bare interactive terminal path to Krona.
`src/krona/profile.rs` prefers enabled native profiles from the `navigator`
and `krona-fallback` bindings, can reuse a uniquely identified loaded
configured model, and otherwise offers a choice among remaining profiles.
An unusable or cancelled selection does not open the workspace.
`src/krona/mod.rs` pins its launch and project directory, supplies preparation
callbacks, and rechecks identity, project discovery and emptiness before
dispatching initialization. `src/krona/mcp.rs` uses bounded
newline-framed messages, requires initialization before listing or calling
the tools, and checks checkout identity before a project read. The
projections in `queries.rs` validate selectors, use cursor-bound list pages,
and keep local document views separate from bounded model-facing file
pages. Local reads reject parent traversal and symlinks. Session selectors
check private record files and their native metadata before showing history.

`krona/command.rs` parses the public command tree and rechecks scope before
dispatch. `bark/tui/workspace/embedded.rs` drives that dispatch independently
of rendering and records a running disposition before starting a child.
`bark/tui/workspace/actions.rs` also captures structured answers handled
by the native parser itself, including `--version`. A non-success step
settles the batch and skips its suffix. `krona/journal.rs` binds records to
a scope and execution owner, rejects a missing index with retained records,
and blocks admission after an unsettled or unknown effect. Records live
under the project's private `.kvist/sessions/krona/` or the standalone
XDG data route. A matching live interpretation may propose a new batch;
the journal rejects already attempted argument digests for that request
and bounds continuation. The supported mechanical binding extracts the
recovery approval from a matching successful preview; the bound value
does not enter the journal. Native input and exclusive-terminal requests
stay in Bark.

`workspace_feed.rs` carries bounded presentation events separately from
protected evidence. Agent detail is displayed by the Skott view; native
command and task progress remains in Bark. `agent/live.rs` sends bounded,
redacted non-streamed reasoning to the live Skott feed; the protected
journal records its length rather than the reasoning text. Protected
session references can be recorded in the handoff without restoring
authority on reopen.

The 35 selected cases in `../tests/maerg/krona.rs` and
`../tests/maerg/protected_authoring.rs` passed, including invalid binding
admission, private standalone storage, a skipped suffix after native
failure, post-dispatch recording failure, and reopening retained output
in standalone Bark without agent details on screen. These are fixture
observations, not component acceptance or live-provider evidence.

Follow-up PTY cases passed with the selected navigator profile removed
while a command was held and with the workspace narrowed to 58 columns.
They observed the completed native outcome and pending interpretation on
reopen without replay, checked the shared theme on the frame and each
view, and exercised navigation, isolated drafts, and Markdown, source,
literal, log, and diff rendering. Separate Skott and Blad cases passed for
stale or duplicate result correlation and host shortcuts during document
search. Repeating already-attempted argv after a settled boundary still
requires a new operator request.
