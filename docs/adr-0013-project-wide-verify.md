# ADR-0013: Project-wide verification as an operation, not a queue

Status: Accepted (implemented in `maerg/src/task_commands/verify.rs`)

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
   other packages — is legitimate.
3. Runs, in order: `cargo clippy --offline --locked --all-targets --
   -D warnings`, `cargo build --offline --locked`, and `cargo test
   --offline --locked`. Each stage reuses the durable success cache
   for identical tracked inputs; failures are never cached, so a red
   stage is always re-observed. Exit 101 is reported as a verdict,
   not swallowed as if it were an infrastructure error.
4. Reports which completed tasks are validated without change (only
   when every stage is green) and fails the command if any stage is
   red.

### What `--fix` does

One project-wide fixer pass, not per-component fixes:

1. Lint first: `cargo clippy --fix` over the union of every runnable
   member's `src/` and `tests/`, then `cargo fmt`. Clippy runs first
   because its output is the most likely to require reformatting.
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
  the green/red report rendering.
- The full `kvist-maerg` library test suite passes.
- An end-to-end `kvist verify` run against this project is blocked
  in the sandbox environment by missing host provisioning (the
  configured `galla` runner and sav registry are not installed under
  `/home/stefan`), which affects every sandboxed command equally;
  the command fails closed with the same approval guidance as
  `task run` rather than reporting a vacuous success.
