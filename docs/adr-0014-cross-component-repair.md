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

`kvist verify --fix` runs bounded Developer repair for stages still
red after mechanical fixes. It does not dispatch an agent for a runner
failure without a verdict. A failed, unavailable or escalated session
does not block subsequent stages. The same mechanism is dispatched by the
deferred post-drain integration pass when
`task_run.cross_component_repair` is enabled (the default).

The Developer receives compiler and test diagnostics, including both
output streams. It can list files, read bounded pages, stage exact
replacements, and execute the approved offline checks against the private
candidate. It gets no shell, direct live-write access, or credentials.
Kvist requires a passing candidate check before digest-pinned publication,
records the candidate under `.kvist/repair/`, then checks the live workspace
and revisits invalidated earlier stages. A session that cannot run is
reported rather than aborting verification.

### Write scope

- Reads are project-wide, including non-source fixtures, custom target
  paths and intent, but exclude private runtime, VCS internals, and
  credential paths. Reads do not follow links outside the project.
- Writable: recognized source files across the project, including nested
  components, external blackbox suites and benchmarks. Source additions
  require an existing directory and an absent destination. Non-source
  fixtures, intent, workflow state, dependency material and lockfiles
  are not writable.
- A projected `Cargo.toml` is writable only for additive target
  registrations that do not disable or redirect existing targets.
  Other manifests remain read-only without an equivalent native guard.
- Tests may be edited, but never weakened: no deleting a test, no
  `#[ignore]`, no removing or loosening an assertion, no changing
  an expected value. A test that encodes intent and is wrong is a
  decision, not a repair.
- Proposals are bounded (32 files, 2 MiB each) and validated
  against the live files before publication; publication uses
  digest-pinned replacement, and a changed preimage refuses the
  edit.

### Escalation

When the fix requires changing intent, a public API, or a
dependency — or would weaken a test — the session stops and
escalates. The caller reports the scheduling hint; staging a plan
requires a separate `kvist task plan` invocation. Verification never edits
intent or replaces scheduled component work: a contract change may ripple
into requirements and design, which cross-component repair is
intentionally not authorised to handle.

### Invocation

- Manual: `kvist verify --fix [--tests …]`. `--cross-component` is an alias.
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
- Test selection does not require a model. Repair beyond mechanical
  fixes requires an enabled native Developer profile.
