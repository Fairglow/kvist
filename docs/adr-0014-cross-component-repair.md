# ADR-0014: Cross-component repair as a separately authorised operation

Status: Accepted (implemented in
`maerg/src/task_commands/cross_component.rs` and
`maerg/src/task_commands/cross_component/session.rs`)

## Context

ADR-0013 made `kvist verify` a whole-workspace check and
`kvist verify --fix` a mechanical fixer (clippy, fmt) over member
`src/` and `tests/`. The deferred whole-workspace integration pass
after a drain reported failures but never repaired them. In
practice, cross-component breakage — a producer and a consumer
disagreeing about an API, a blackbox harness that no longer matches
the behaviour it exercises, a test encoding a stale expectation —
had nowhere to go: component tasks have a one-component write
scope, so the failure was classified as the current task's fault,
four repair rounds were spent, and the task was blocked.

Three facts shaped this decision:

1. Component tasks must verify only what they own. A component
   task's gate is now lint, build, and its whitebox unit tests
   (`cargo test --lib --bins`); integration targets gate
   integration, not component tasks.
2. Repair rounds must not be spent on failures the attempt did not
   cause. Failures are classified before any round is spent
   (introduced, pre-existing, external, integration-only,
   environment, intent), from stable signatures seeded by the
   preflight baselines.
3. Repair is not development. Restoring green against existing
   intent is a different authority from changing intent, a public
   API, or a dependency, and must not silently become the latter.

## Decision

`kvist verify --fix --cross-component` runs, after the mechanical
fixers, one bounded cross-component repair session per red stage
(lint, build, test — at most three), in stage order, each followed
by a recheck of that stage. A session that publishes edits or
escalates ends the lane (the tree changed, or a decision is
needed); a session that is `Unavailable` does not block the next
stage. The same sessions are dispatched automatically by the
deferred post-drain integration pass when
`task_run.cross_component_repair` is enabled (the default).

The session is a tool-free model call over frozen excerpts. The
model returns complete file replacements; Kvist validates and
publishes them digest-pinned, then rechecks the stage. Published
edits are retained first at `.kvist/repair/<stage>.json` (paths,
preimage digests, contents) so a still-red recheck is recoverable
exactly, and a session that cannot run is reported as `Unavailable`
rather than aborting the verify report.

### Write scope

- Writable: every runnable member's `src/` and `tests/`, every
  `build.rs`, and the reserved `tests/<member>/` blackbox suites.
  The blackbox suites are test material, and fixing them together
  with the components they exercise is the point of the mode.
- Read-only intent, by basename wherever it lives:
  `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`,
  `ROOT_CONTRACT.md`, `kvist.toml`. Never staged, never mounted
  writable, never published.
- `Cargo.toml` is writable only for target registrations
  (`[[test]]` / `[[bench]]` / `[[example]]` name, path, harness).
  Dependency, feature, version, and workspace-member changes
  escalate.
- Tests may be edited, but never weakened: no deleting a test, no
  `#[ignore]`, no removing or loosening an assertion, no changing
  an expected value. A test that encodes intent and is wrong is a
  decision, not a repair.
- Proposals are bounded (32 files, 256 KiB each) and validated
  against the live files before publication; publication uses
  digest-pinned replacement, and a changed preimage refuses the
  edit.

### Escalation

When the fix requires changing intent, a public API, or a
dependency — or would weaken a test — the session stops and
escalates. The caller stages a plan on the owning component through
the existing task-planning path (`kvist task plan` semantics) and
reports the scheduling hint. It never edits intent and never
replaces scheduled component work: a contract change may ripple
into requirements and design, which cross-component repair is
intentionally not authorised to handle.

### Invocation

- Manual: `kvist verify --fix --cross-component [--tests …]`.
- Automatic: after a project-wide drain, when the deferred
  whole-workspace integration check is red and
  `task_run.cross_component_repair` is enabled. It never runs
  inside a task's own repair rounds, and never blocks completed
  tasks. Without an enabled native Developer model, the pass
  reports `Unavailable` and changes nothing. When the
  verification lane itself cannot run, the deferred pass reports
  that explicitly instead of omitting the integration result.
  A task whose verification fails only outside its write scope is
  deferred with a pointer to this trigger (not repaired in place),
  so its evidence stays attributable to its own attempt.

### Diagnostics

A stage that obtains no verdict (for example a stale sandbox
runner rejecting a newer argv shape) preserves the runner's own
diagnostic in the report instead of reporting only "no verdict",
and `kvist verify` records the running binary's identity so a
stale install is visible rather than masquerading as a source
failure.

## Consequences

- A red whole-workspace stage now has an owner: the mechanical
  fixers first, then cross-component repair, then a scheduled
  component task. The deferred integration pass no longer only
  reports.
- Component tasks stop blocking on integration-only breakage, and
  repair rounds are spent only on introduced failures.
- The repair session's authority is deliberately broader than a
  component task's and narrower than development. The guard rails
  (intent read-only, test anti-weakening, digest-pinned
  publication, mandatory re-verification) are the price of that
  breadth, and they are enforced in code, not only in prompts.
- This does not replace scheduled work to update a component for
  a contract change. That work still goes through the component's
  queue, where requirements, contract, and design can be updated
  together.

## Verification

- Unit tests cover the write-root computation (including external
  suites and stray `tests/` directories), intent-by-basename,
  manifest registration-only edits, test-weakening detection, and
  proposal validation.
- Failure classification is unit-tested for environment,
  pre-existing, intent, and integration-only cases.
- `kvist verify --tests unit` passes on this project; the
  integration selection and `--cross-component` require a native
  Developer model and are exercised by the deferred pass in
  configured projects.
