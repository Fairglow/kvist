# Writing and scheduling tasks

Start with the **outcome**, not the edits you expect an agent to make. Pick the
component that owns the outcome. If an idea crosses component boundaries, plan
one component at a time: agree on the relevant consumer contract first, then
plan separately for each affected component. Do not copy peer internals into
a task or create cross-queue execution dependencies.

## From an idea to ready work

```bash
# Draft and review work; does not change intent or run tasks.
kvist task plan storage --idea 'Show a distinct message when the work queue is empty.'

# After reading the preview, use the exact numbered response it prints.
kvist decision storage actions
kvist decision storage do 1  # Use the actual number shown for this plan.

# Review what is schedulable, then run it under existing execution policy.
kvist task next storage
kvist task run storage
```

The planner uses the configured architect model. It can propose exact local
intent edits when an idea needs a new requirement. Put non-goals, a known
reproduction, or an example of success in the idea when available. Edit and
restage the idea if the preview doesn't match what you want; a draft is not
scheduled work. The advisory review evaluates the candidate's intent and
task definitions, not source or implementation. To apply without a shortcut,
use the exact `kvist task apply COMPONENT PLAN_ID --approve SHA256` printed in
the preview. Applying does not run tasks or commit. If the inputs have changed,
stage and review a new plan; an approval never transfers to it automatically.

If work **already paused** for a decision, use `kvist decision COMPONENT`
instead. It shows the blocker and offers ways to discuss, revise, or stage
follow-up work. See the [command reference](command-set.md#45-the-interactive-tui-and-markdown-first-output).

## What makes a task ready?

| Include | Write it so a fresh agent can act |
| --- | --- |
| Outcome and scope | State one observable change. Name the component boundary, fixtures or files if known, and important non-goals. |
| Context and purpose | Explain the starting condition and why it matters. Link to evidence instead of pasting long logs or work history. |
| References and dependencies | Cite exact `DOCUMENT.md#LOCATOR` entries and only real prerequisites. Use local requirements, contract and design, the root contract, or the immediate parent contract. Prefer stable requirement IDs over broad headings. |
| Expected evidence | Name the fixture, exact check, or review deliverable and the result that counts. Include a positive case and a meaningful boundary case when relevant. “Tests pass” or “review complete” alone isn't enough. |

Protected authoring starts from this task definition, not the full intent
documents or queue. Keep the task-specific `context` to a few sentences and
put clause locators in `requirements`; the agent can look up the full clauses
as needed. The task brief and initial instructions share an 8 KiB budget.
For a fixture or reference that must exist before authoring, put its
component-relative `read_file` path in `required_read_paths` (up to eight,
sorted, unique). Kvist checks those files through the normal broker before
inference; a path listed in prose or operator guidance is not a mount.
Flat public-contract suites accept only their own `tests/<file>` inputs.

Use the five phases for distinct outcomes: **implementation** delivers the
behavior with passing white-box tests; **public-contract tests** independently
exercise the published interface; **source review** independently checks code
and test quality; **security audit** records scoped specialist findings
and gaps; **compliance review** compares observed behavior and verification
evidence against intent without source access. A completed report is not
a clean verdict or acceptance. Discrepancies requiring arbitration should
pause dependent work rather than be rewritten as passes.

Use the public delivery ID in selection, status, logs, decisions and recovery.
Each phase keeps a separate durable brief under that shared `item` identity.
Do not use a phase record's internal ID at a command prompt.

Shared quality gates (approved formatting, lint, build and test policy;
independent review and human acceptance) are the common Definition of
Done. They do not replace the per-task evidence above. A task may be
schedulable by dependencies but still need a clearer brief.

Protected native authoring sees line hints in its selected intent files and a
bounded summary of direct prerequisites. A retained verification observation is
historical, not a fresh pass or a human acceptance decision.

For each implementation and contract-test pair, name **one observable behavior, one starting
file or fixture, one exact regression, and explicit non-goals**. Make the smallest
authorized edit that proves or delivers the behavior, then cite the changed file
in `report_result`. Read-only investigation, identical writes, and reverted edits
are not file evidence. For tasks with named regressions, the host requires a
confirmed net edit before starting verification. Use `read_file` for known locations and
`search_files` for a literal query under a narrow component-relative path.
Search counts directory entries as it visits them (no pre-scan), shares a 10,000
entry, 8 MiB, and cooperative two-second budget per tool turn, and labels partial
results. It does not expose a shell or invoke `grep` or `rg`.

Rust components register an unconditional Cargo integration target named
`kvist-contract`. Its entry is `tests/<component path>/contract.rs` from the
project root. Mirror the actual project-relative component path, including any
namespace directories. For example, `sav/` registers
`path = "../tests/sav/contract.rs"` in `[[test]]`; `sav/session/` uses
`../../tests/sav/session/contract.rs`. Keep each suite's own files directly in
its directory; subdirectories belong to descendants, not to the parent suite.
The project-root `tests/` is reserved for this layout in projects using the
external lane. A project-root component or Cargo package needs to move below
the project root before opting in, so ordinary root-package tests cannot
overlap external suites.

The author sees its own flat suite as `tests/` and the public intent, not
descendant suites or the component tree. Use downstream crate imports, not `#[path]`, `include!`, or
component-private fixtures. Cargo still mounts read-only build inputs while
compiling and running the target; it does not provide a source-free test runtime.
If a contract assertion fails, retain it and schedule a new implementation task
linked to the same requirement. That task must pass both suites without changing
the public tests. When remediation is added through a decision plan, its
implementation precedes the failed assertion's reverification; its own new
public tests wait until the pinned tests are green. Once the corrective
implementation completes, reopen if needed with
`kvist task transition COMPONENT TASK_ID pending`, then run
`kvist task run COMPONENT TASK_ID`; Kvist reverifies the unchanged suite without
calling the author. The external authoring lane currently requires Rust.

Use the planner to **draft** splits, not to rewrite queued work automatically.
Keep existing task IDs, history, and open requirements traceable. Review the
dependency changes and approve the exact plan. If work has already paused, revise it through the decision
workflow; if a retained run no longer matches approved definitions, use
[run recovery](recovery.md) rather than editing its ledger.

## Local manual draft

`kvist task plan COMPONENT --import FILE` skips model drafting. Add
`--review-exception 'reason'` only for a deliberate, exact-plan review
exception; it also works offline without an architect model. A draft can
contain up to 16 ordered work items. It does not contain a whole queue,
timestamps, status, acceptance or recovery fields.

For a Rust component whose requirements already contain `REQ-EMPTY-QUEUE`,
save this as `draft.json`:

```json
{
  "schema_version": 1,
  "rationale": "Distinguish no work from work blocked by prerequisites.",
  "items": [{
    "id": "empty-queue-output",
    "title": "Distinguish empty and blocked queues",
    "context": "The status command currently uses one message for both cases.",
    "purpose": "Let an operator tell whether action is required.",
    "requirements": ["REQUIREMENTS.md#REQ-EMPTY-QUEUE"],
    "regression_tests": ["empty_queue_has_distinct_message"],
    "implement_code": {
      "description": "Change the empty-state renderer and add white-box coverage for the formatting branch.",
      "expected_outcome": "All component tests pass and blocked-state output is unchanged."
    },
    "contract_tests": {
      "description": "Exercise public status output from empty and blocked queues in the external suite.",
      "expected_outcome": "The named public case runs and passes with the approved component suite."
    },
    "source_review": {
      "description": "Review renderer structure, error behavior and the test coverage for both states.",
      "expected_outcome": "Concrete material findings are held for a decision; preferences remain advisory."
    },
    "security_audit": {
      "description": "Review handling of queue-derived text in the two status branches.",
      "expected_outcome": "Record findings and coverage gaps with source or test evidence."
    },
    "compliance_review": {
      "description": "Compare the independent observation and test evidence to REQ-EMPTY-QUEUE.",
      "expected_outcome": "Record whether each display case is supported and identify any discrepancy."
    }
  }]
}
```

Use optional `depends_on` for existing or earlier generated public task IDs. Use
optional `document_edits` entries with `path`, unique exact `before`, and
literal `after` when a clause needs to be added or revised. The planner
validates new locators in the materialized candidate; supported locators
are Markdown headings or visible `REQ-ID:`-style labels. It does not infer a
clause from an example in a code block or accept an ambiguous heading.

For public-contract tasks `regression_tests` is required. Name exact, unique
libtest cases (not shell commands, wildcards, or doctest labels). The host
requires the named cases to run and pass in the external target and the
complete approved component suite to pass. Compilation and infrastructure
errors, timeouts, cancellation, skipped cases and truncated output cannot
satisfy the gate.

## Ownership and practices

Agents can draft and explain work, edit authorized implementation files, and
propose a decision when blocked. **Kvist** owns scheduling, status, timestamps,
verification records and recovery. **Humans** approve the exact plan and
accept, block, or reset supervised implementation attempts using
`kvist task finalize COMPONENT TASK_ID ATTEMPT_ID`. A manual `task transition`
to `completed` runs approved verification; it isn't a substitute for
evidence-bound acceptance of a supervised attempt.

The checklist draws on [INVEST](https://agilealliance.org/glossary/invest/) for
small testable work, [Given/When/Then](https://cucumber.io/docs/gherkin/reference/)
for concrete examples, and the [Scrum Guide](https://scrumguides.org/scrum-guide.html)
for a shared Definition of Done. [Long-running agent harnesses](https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents)
and [separate planning and evaluation](https://www.anthropic.com/research/harness-design-long-running-apps)
inform the bounded handoff and independent-review design. These are engineering
precedents, not a standards-conformance claim.
