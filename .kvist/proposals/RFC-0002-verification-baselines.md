---
proposal_id: RFC-0002
revision: 2
status: draft
target_component: maerg
---

# Verified component baselines and scheduled cleanup

## Recommendation

Start ordinary development from a verified clean component baseline. When
that baseline is red, prepare a separate cleanup task rather than extending
the feature task to fix it. Hold ordinary tasks that rely on the same
baseline; keep eligible peer components moving. Reuse an exact, current
result within a run to avoid testing unchanged inputs for every task.

A matching failure before and after an edit is useful for triage, but does
not prove that no regression was introduced: a failing case can mask another
assertion, and a build or test runner can stop before executing the full
suite. Do not equate "no additional observed failures" with a pass.
[The root contract](../../ROOT_CONTRACT.md#change-and-compliance-rules)
requires passing approved checks for task completion.
This draft does not change that requirement or authorize any queue changes.

Today Maerg's protected Rust preflight distinguishes some shared verification
lane failures from ordinary assertion failures. It does not require the test
baseline to be green, schedule cleanup, or let failing tests count as passing
post-authoring verification. The first delivery would build on this preflight
and the existing task planning, verification, and recovery paths.

Storage exhaustion and missing toolchain inputs are infrastructure failures,
not outcomes for a model to repair. Public-suite compilation is different:
a located pre-test error in the owned suite can receive one source-blind
correction, with generated public API documentation. An executed assertion
failure cannot use that path.

## Admission and evidence

- Before the first authoring phase, run the approved component checks on the
  actual pre-edit input. For detached execution, use the admitted committed
  projection, not the publishing worktree. For the shared checkout, bind the
  evidence to the exact admitted inputs and do not treat another task's
  unfinished changes as the baseline. Verify the component's own suites,
  including its registered public-contract tests; do not run peer suites
  just because they are build inputs.
- Bind results to the component and source projection, approved commands and
  suite inventory, toolchain and runner, lockfile, and effective execution
  policy. Recheck that identity before reuse and dispatch. Reuse only within
  the run and only while inputs match; a changed base or inconsistent
  observation needs fresh verification. Keep host-recorded, bounded, redacted
  evidence with stable suite, target, and case identities. Do not attribute
  failures by case name or exit code alone.
- Bind declared prerequisite outputs to the admitted projection, not merely
  to the producer's queue state. If an expected public API or named output is
  absent, fence only its dependants and reference the exact missing output and
  its producer. Do not copy signatures into task briefs: use the Rustdoc view
  for APIs and keep test-only fixture setup in the public suite. Use separate
  statuses for infrastructure, missing input, missing delivery, task-owned
  regression, and an unresolved intent decision.
- A complete pass admits ordinary work. For a test failure that can be
  attributed to a case, allow at most two diagnostic reruns on unchanged
  inputs under the same approved policy. Retain every outcome. The same
  reproducible failure is a baseline defect; mixed pass/fail results are
  instability, not a pass. A build or runner failure, timeout, lost evidence,
  or incomplete inventory is unverified, not a set of ignorable cases.
  Cancellation stops scheduling under the existing rules. Route environment
  faults to the owner of the affected prerequisite; stop all affected work
  on a genuinely shared fault and fail closed on uncertain effects.
- Run all applicable approved checks on the changed snapshot before
  completion. If a failure first appears after authoring, compare the exact
  original inputs and the edited inputs under the same policy with the same
  bounded diagnostic budget. A failure only observed after the edit stays
  with that task, whether reproducible or intermittent. A failure also seen
  on the original inputs may warrant separate cleanup, but the original task
  remains held with its evidence and authored changes intact. Verify it
  afresh after cleanup and ordinary reconciliation; do not replay authoring
  merely to rerun checks.

## Cleanup ownership

- Maerg prepares one durable, deduplicated cleanup proposal for the affected
  component, verification scope, and failure or blocker identity. Link
  repeated observations and affected tasks to it. Use the existing exact
  task-plan approval path to schedule it; a proposal or a diagnostic is not
  a queue insertion. If preparation or scheduling cannot be recorded, report
  that failure and keep the hold. Do not create recursive cleanup jobs when
  the cleanup itself fails.
- A `developer` executes an approved cleanup task under the usual sandbox and
  write boundaries. That task may start red for the specific failure or
  instability it owns, not bypass execution approval or other prerequisites;
  it must finish green. For flaky tests, require a regression or evidence
  that exercises the corrected source of nondeterminism, plus fresh clean
  verification; one lucky pass does not close the cleanup.
  Independently authored public-contract assertions remain in force. Fix
  the implementation, or use the existing independent fixture correction
  path if the fixture is wrong.
- An agent can report an observed failure or request triage, but gets no
  general-purpose cleanup tool, no queue or policy writes, and no authority
  to waive a check. It can repair a regression it introduced using its
  existing task-scoped tools. The `architect` scopes ambiguous or
  cross-component cleanup; the `security-reviewer` provides independent
  assurance when isolation, security assertions, or trust in the verifier
  is at issue, not edits or task scheduling.

## Delivery and exit criteria

After explicit acceptance, prepare Maerg's requirements, contract, design
and task queue through the normal delivery process. Start with protected Rust:
exercise clean admission, a red baseline with no ordinary model dispatch,
deduplicated cleanup, an independent peer continuing, successful cleanup
and fresh reverification, a new regression, a fail-then-pass test, and
unavailable or changed verification inputs. Exercise both shared and
detached execution. Test that a crash or interruption neither duplicates
cleanup nor releases dependants. Independently verify the public behavior
and audit the evidence and authority boundaries before compliance review.

Do not ship differential completion in the first delivery. If throughput
still warrants it, evaluate an explicitly approved opt-in for unchanged,
repeatable white-box failures only, using full comparable before/after
inventories and separately scheduled cleanup. Modified, removed, skipped or
new failing cases, incomplete evidence, and contract or security failures
would not qualify. A no-new-failures outcome could record progress, but
would not count as completion, release dependants, or substitute for a fresh
green acceptance check under the current root contract.
