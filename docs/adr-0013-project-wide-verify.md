# ADR-0013: Project-wide verification as an operation, not a queue

Status: Accepted (implemented in `maerg/src/task_commands/verify.rs`).
Amended by ADR-0014, which adds cross-component repair for stages
that remain red after the mechanical `--fix` pass.

## Context

`kvist task run` drains components one at a time, and after a drain a
single deferred whole-workspace integration pass runs — but its result
is only reported. It never blocks completed tasks and never dispatches
repair work; the owning component's next task is responsible for
fixing any integration failure it can influence. That leaves three
gaps:

1. There was no user-issuable command to run lint, build, and tests
   for the whole project on demand.
2. A red integration result did not schedule anything; work continued
   on top of a broken workspace.
3. It was not possible to tell which completed tasks were already
   validated against unchanged inputs, so validation work was repeated
   instead of expedited.

Two designs were considered.

## Option A: a project-wide queue

A single queue at the project root, holding cross-component tasks.

Rejected. Per-component `TODOS.yaml` queues are the reviewed,
revision-bound authority: each task is bound to the exact
`REQUIREMENTS.md` / `CONTRACT.md` / `DESIGN.md` revisions that were
reviewed, and task selection, lifecycle, and finalization all key off
that binding. A global queue would duplicate that authority and drift
from it. The component queue stays the only queue.

## Option B: a project-wide operation (chosen)

`kvist verify [PROJECT_DIR]` and `kvist verify --fix` run one
whole-workspace check through the existing approved sandbox topology.
No queue is created, moved, or completed. The durable verification
cache already keys success by tracked input fingerprints, so a green
stage proven against unchanged inputs is evidence that completed
tasks in those components need no further work.

### What `kvist verify` does

1. Loads the project configuration and the approved execution policy
   (the same approval `task run` requires).
2. Discovers runnable components and projects the whole workspace in
   one Cargo context (`SnapshotPurpose::Workspace`), so a virtual
   workspace root — no `package` table, `default-members` selecting
   other packages — is legitimate. The projection mounts every member's
   registered external `tests/<member>/` contract suite read-only
   (single-component verification mounts only its own), because every
   member's `[[test]] kvist-contract` target points outside its
   package directory; omitting them made `cargo clippy --all-targets`
   and `cargo test` fail inside the sandbox with "can't find
   integration-test `kvist-contract`" although the files exist on the
   host. The suites stay in `tests/<member>/`, outside the components,
   as intentionally blackbox tests that cannot reach component
   internals, and only their manifest-relative `[[test]] path`
   declaration (`../tests/<member>/contract.rs`) contains `..` — all
   paths Kvist itself constructs are normalized absolute paths.
3. Runs, in order: `cargo clippy --offline --locked --all-targets --
   -D warnings`, `cargo build --offline --locked`, and a test stage
   selected with `--tests`. Unit tests are the `#[cfg(test)]` modules
   inside a component's `src/` (whitebox, in-crate); integration
   tests are the integration-target files (`tests/` inside a
   component, plus the external blackbox `tests/<member>/` suites).
   The three selections are exact, distinct Cargo argv shapes:
   `unit` is `cargo test --offline --locked --lib --bins --workspace`
   (both `--lib` and `--bins` together, so bin-only packages are not
   dropped); `integration` is `cargo test --offline --locked
   --workspace` followed by one `--test NAME` pair per integration
   target the projection enumerates — explicit `[[test]]` names and
   auto-discovered `tests/` targets, excluding `test = false` and
   `required-features` targets, exactly as `--tests` would select
   them. Naming the targets is what makes it integration-only:
   Cargo's `--tests` is a kind filter, not a restriction, and
   `--test NAME` only adds targets, so an un-named invocation would
   run the unit tests too. `both` (the default) is `cargo test
   --offline --locked --lib --bins --tests --workspace`. All three
   carry `--workspace` because the stage runs from the workspace
   root, whose `default-members` need not cover every member. The
   report names the selection on the `test` stage and in its JSON
   `tests` field, and the durable cache keys success
   on the exact command string, so a green unit-only run never stands
   in for an unrun integration suite, or vice versa. Each stage reuses
   the durable success cache for identical tracked inputs; failures
   are never cached, so a red stage is always re-observed. Exit 101 is
   reported as a verdict, not swallowed as if it were an
   infrastructure error.
4. Reports which completed tasks are validated without change (only
   when every stage is green) and fails the command if any stage is
   red.

### What `--fix` does

One project-wide fixer pass, not per-component fixes:

1. Lint first: `cargo clippy --fix` over the union of every runnable
   member's `src/` and `tests/`, then `cargo fmt`. Clippy runs first
   because its output is the most likely to require reformatting. The
   fixer roots never include the reserved `tests/<member>/` blackbox
   external suites at the project root: the root's `src/` and `tests/`
   count only when the root manifest is itself a package (a `package`
   table), so a bare virtual workspace cannot turn the suite
   namespace into a writable fixer root.
2. Build and test have no safe automatic fix. Tests are never edited
   by the fixer.
3. Fixes are staged in a private candidate inside the sandbox and
   published only for `.rs` files that already existed and still
   match the digest the fixer observed. The candidate bounds are
   sized for the whole workspace (Kvist's own `src/`/`tests/` union
   is ~13 MiB), not a single component. A fixer that changes nothing
   still leaves the next fixer to try; a fixer that could not run is
   reported with its reason instead of being mistaken for a no-op.
4. Intent documents (`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`,
   `TODOS.yaml`, `Cargo.toml`) are never staged, never mounted
   writable, and never published. A failure that can only be fixed by
   changing intent is a component-level task, not a project-wide fix.
5. After fixing, the stage is rechecked. The command succeeds only
   when every stage is green after fixing; otherwise it fails with
   the remaining diagnostics.

### Why one session, not per-component fixers

A single pass sees the whole workspace, so a fix that satisfies one
component cannot silently break another without being seen. The
trade-off — one session holds a lot of context — is acceptable
because the fixer only edits `src/`/`tests/`, and the component-level
fixer remains available for the one case it is needed: material
changes to intent documents, which are structurally outside the
project-wide fixer's reach.

## Consequences

- `kvist verify` is the single entry point for "is the whole project
  green?" and `kvist verify --fix` is the single entry point for
  "make the mechanical parts green". New development should not start
  on top of a red `kvist verify`.
- The deferred integration pass after drains still reports only; it
  is now superseded by an explicit command for anything the user
  wants checked on demand.
- The workspace projection reuses the existing offline Cargo lane, so
  vendoring, lockfile, and toolchain enforcement are unchanged.
- The fixer's write scope is the union of member `src/`/`tests/`
  roots, computed from component discovery, and enforced again at
  publish time. No new approval surface is introduced.

## Verification

- Unit tests cover the fix ordering (clippy before fmt), the absence
  of automatic fixes for build/test, the fix-root computation, and
  the green/red report rendering. The test-selection argv shapes are
  pinned in the native-Cargo tests and round-trip through Galla
  validation; the selection labels and CLI-to-workspace mapping are
  pinned in the `verify` tests.
- The full `kvist-maerg` library test suite passes.
- An end-to-end `kvist verify` run against this project is blocked
  in the sandbox environment by missing host provisioning (the
  configured `galla` runner and sav registry are not installed under
  `/home/stefan`), which affects every sandboxed command equally;
  the command fails closed with the same approval guidance as
  `task run` rather than reporting a vacuous success.
