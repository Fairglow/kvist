# Writing and scheduling tasks

Start with the **outcome**, not the edits you expect an agent to make. Pick the
component that owns the outcome. If an idea crosses component boundaries, plan
one component at a time: agree on the relevant consumer contract first, then
plan separately for each affected component. Do not copy peer internals into
a task or create cross-queue execution dependencies.

## Write the handoff before scheduling

Use this outline for `--idea`, a manual draft, or a proposed revision. It is
prose guidance, not new queue fields. Include only what the next author needs;
say what is unknown rather than guessing.

```text
Why now: With <small fixture or input>, <entry point or command> currently
         produces <observed result>. This matters because <operator impact>.
Done when: The same input produces <exact observable result>; <nearby case>
           still produces <result to preserve>.
Start here: <local symbol, public entry point, or evidence path> and
            <first useful check>. Keep <relevant non-goal> out of scope.
Inputs and evidence: <approved clause>, <existing fixtures or their producers>,
                     and <test case, verification lane, or review deliverable>.
```

“Fix status when nothing runs” leaves the author to decide what “nothing”
means. A usable handoff is: “In a fixture project, run `kvist status storage
--format text` with no tasks, then with a pending task waiting on an incomplete
prerequisite in `blocked` with a recorded reason. The empty queue should say
`No tasks queued`; the blocked queue should keep its existing diagnostic,
including the reason. Start at the local status renderer; do not change
scheduling or JSON output.” If that distinction isn't settled in intent,
propose it for review instead of assigning the agent to decide it during
implementation.

## From an idea to ready work

Run these commands directly, or press `Ctrl+B` from Krona and omit the
`kvist` prefix. The planner still uses the configured architect, not
Krona's navigator.

```bash
# Draft and review work; does not change intent or run tasks.
kvist task plan storage --idea \
  'In status text, show "No tasks queued" for an empty queue. A queue waiting on a blocked prerequisite must still show its blocker and reason. Start at the local status renderer; leave scheduling and JSON unchanged.'

# After reading the preview, use the exact numbered response it prints.
kvist decision storage actions
kvist decision storage do 1  # Use the actual number shown for this plan.

# Review what is schedulable, then run it under existing execution policy.
kvist task next storage
kvist task run storage
```

The planner uses the configured architect model. It can propose exact local
intent edits when an idea needs a new requirement, but it cannot inspect the
source tree to confirm a path, signature, or fixture. Supply known starting
points in the idea and check them against the authorized view. The preview
shows each phase's brief, declared inputs and named regressions when present.
Restage if the handoff or intent doesn't match; a draft is not scheduled work.
The advisory review evaluates the candidate's intent and task definitions,
not source or implementation. To apply without a shortcut,
use the exact `kvist task apply COMPONENT PLAN_ID --approve SHA256` printed in
the preview. Applying does not run tasks or commit. If the inputs have changed,
stage and review a new plan; an approval never transfers to it automatically.

If work **already paused** for a decision, use `kvist decision COMPONENT`
instead. It shows the blocker and offers ways to discuss, revise, or stage
follow-up work. See the [command reference](command-set.md#45-the-interactive-tui-and-markdown-first-output).

## How to write each `TODOS.yaml` field

A task is a handoff to someone who has not read the conversation. Specify one
observable change or review deliverable, a good place to start, and enough
evidence to decide when to stop. If two behaviors can be tested and delivered
independently, schedule separate delivery items. For example, removing a
scrollbar and changing the footer format need separate evidence even if they
ship together.

Keep requirements in `REQUIREMENTS.md`, consumer guarantees in `CONTRACT.md`,
and design decisions in `DESIGN.md`. The task selects the relevant clauses
and turns them into a bounded step; it does not replace them.

| Field | What to write |
| --- | --- |
| `id`, `item` | Give each phase a stable, queue-unique lowercase kebab-case `id`. When grouping phases, use the same public `item` for all of them. Preserve IDs when refining work so evidence stays traceable. |
| `kind` | Choose `implementation`, `contract-test`, `source-review`, `security-audit`, or `compliance-review` for new delivery work. Put the implementation and its focused component regressions in the `implementation` phase. The queue also supports standalone `test` tasks. |
| `title` | One line naming the change or deliverable: “Omit the vertical scrollbar,” not “Fix rendering.” |
| `description` | Say what to do, where to start (an existing symbol, file, fixture, or public entry point), and the first useful assertion or edit. Name files the agent should create here. State directly relevant behavior to preserve as an expected result. |
| `context` | Give the facts that would otherwise cost an investigation: the fixture, invocation, current result, and any surprising constraint or choice already made. Link to durable evidence accessible to the phase instead of pasting logs, whole documents, or chat history. In a `task plan` draft this field is shared across phases; keep role-specific details in the phase descriptions. |
| `purpose` | Explain why the change matters in one sentence, e.g. “Keep terminal mouse selection free of scrollbar glyphs.” Don't restate the implementation. |
| `expected_outcome` | Given the relevant input and setup, state what an observer should see and what must stay unchanged. Include a negative or unchanged case when it distinguishes success from an overbroad fix. For reviews, name the evidence and report needed, not the verdict you want. “Tests pass” is a shared quality gate, not the outcome. |
| `requirements` | Cite the exact approved clauses, e.g. `"REQUIREMENTS.md#R-007"`. Prefer stable IDs to broad headings; check that each locator resolves uniquely. Supplement the local requirement with relevant design or allowed contract locators, not peer internals. If intent is unsettled, resolve it before implementation. |
| `depends_on` | In YAML, list the IDs of earlier phases in the same queue that really must complete. Depend on the producer of a required artifact (or its verification phase if passing evidence is required). Don't add ordering just because two tasks touch the same area; it can strand otherwise runnable work. |
| `required_read_paths` | List only existing files that must be readable before this authoring phase can begin. Omit optional pointers, directories, and files this phase is to create. |
| `regression_tests` | For Rust, name exact libtest cases that must run and pass, including the module path for nested cases. Prefer a discriminating check and a meaningful boundary case over a long list. Required for `contract-test`; for implementation, pin task-specific component regressions when useful. |

Keep the four lists `depends_on`, `requirements`, `required_read_paths`, and
`regression_tests` sorted and duplicate-free. Quote YAML strings with
punctuation when needed, especially `DOCUMENT.md#LOCATOR` references. Let Kvist
populate and maintain queue revisions, `status`, `timestamps`,
`blocked_reason`, and attempt/recovery/acceptance metadata. Don't clear a
blocker by editing its state fields.

### Inputs are not outputs

`required_read_paths` is a **preflight check**, not a list of files the agent
may edit. Kvist checks up to eight exact, broker-readable, component-relative
file paths before inference on authoring phases only. No globs, absolute
paths, or `..` segments. Listing a path grants neither a mount nor write
authority. In a flat public contract suite the paths are relative to the
authoring view, such as `tests/contract.rs`, not paths into component source.
Name review evidence in prose, not in `required_read_paths`.

For example, the following is one phase of a Blad delivery item, not an entire
queue. The existing syntax lookup is an input; `src/syntax.rs` is an output.

```yaml
- id: blad-polyglot-source-syntax-precedence
  item: polyglot-source-viewing
  kind: implementation
  title: Select explicit syntax before a file extension
  description: >-
    Start at src/markdown.rs::find_syntax. Create the selection helper in
    src/syntax.rs and add explicit_syntax_overrides_file_extension in its
    test module. Route existing fenced-code tags through the selector using
    the supplied tag alone.
  context: >-
    Reuse the shared syntect assets and preserve fenced-code tag aliases
    and their plain-text fallback.
  purpose: Establish selection precedence before wiring it into rendering.
  expected_outcome: >-
    An explicit Python selection wins for sample.rs, which would otherwise
    select Rust. An unknown fenced-code tag still falls back to plain text.
  requirements:
    - "REQUIREMENTS.md#R-006"
  depends_on: []
  required_read_paths:
    - src/markdown.rs
  regression_tests:
    - "syntax::tests::explicit_syntax_overrides_file_extension"
```

For later work that consumes `src/syntax.rs`, that file **is** an input. The
consumer can list it under `required_read_paths` and depend on
`blad-polyglot-source-syntax-precedence`. The same distinction applies to tests:
an existing fixture can be a prerequisite; a fixture this phase adds is an
output. An existing file being edited may be both an input and an output.
There is no `outputs` field; describe deliverables in the task prose.
For a genuinely missing prerequisite, identify the producer or ask for the
specific artifact, dependency approval, or contract decision. Don't have the
agent guess a missing interface or create a placeholder just to pass preflight.
Kvist reports a missing declared input before creating an attempt. A pending
phase deferred this way needs no reset after the input is available.

### Give a fresh agent a first move

For an existing-code fix, “start at `src/viewport.rs::compose`; render a
document taller than the viewport and check the rightmost body cell before and
after scrolling; preserve the preceding visible text cell” is more useful than
“inspect `src/display.rs` and fix the viewport.” The handoff names the code
that owns the behavior, gives the agent a
first assertion to try, and identifies the existing behavior the edit touches.

Write each brief for its phase alone. For an implementation brief, name the
component test location, fixture, and assertion. For a `contract-test` brief,
name the public entry point, input, and observable result. A sentence earns
its place if it helps choose an input, take the next step, or judge the result.
Leave unrelated paths, future phases, and hypothetical mistakes out of the
handoff; mention adjacent behavior only when the change could affect it.

Spell out setup the result depends on: for example, a checkpoint fixture needs
a Git repository with a committed baseline, and a blocked-queue fixture needs
the task, its prerequisite, and the states that prevent dispatch.
Name the verification lane if it matters. A test that launches real Galla
belongs in the approved outer-host lane, not in a nested sandbox; its evidence
must be collected there. A fixture compile error or an unavailable host
prerequisite is not a failed product assertion. Format and compile the named
test target before running the full verification lane. When a prerequisite is
unavailable, give the owning suite, exact failing operation, and required lane
in the handoff rather than asking the repair agent to edit out-of-scope files.

For source-blind tests, point to approved signatures and exact CLI arguments,
wire shapes, or fixture examples. Put supporting examples in the flat
suite, such as `tests/public-inputs.md`, and declare the file in
`required_read_paths`. If the interface or fixture does not exist yet, schedule
its producer and add that dependency before reopening the test.

Protected authoring can read `TASK_BRIEF.json` for the selected definition,
clause line hints, and bounded direct-prerequisite observations. The initial
message-text budget is 128 KiB, separate from the model's context window. On
refocus, Kvist can carry bounded clauses, read excerpts, and guidance for the
next action. Detailed scope refusals remain in the run log. Keep the brief
self-contained enough to recover the goal without copying whole artifacts.
A retained test result is historical evidence, not a fresh pass or human
acceptance.

Start with `read_file` at the named location or use a literal `search_files`
query under a narrow path if the symbol moved. After that, aim for a focused
test or the smallest justified edit and cite the changed file in
`report_result`. If focused inspection can't supply a required fact or file,
use `request_information` to say what is missing, what was checked, and why
it blocks progress. Put the missing fact in a single line of at most 512 bytes
in `need`; put inspection details in `checked` and the next action in
`unblocks`. A missing signature, fixture, or scoped artifact is an information
request, not a choice of design. If no edits have been applied, Kvist returns
the phase to pending and asks the architect for concrete steps, examples, and
checks before retrying. If the architect identifies an unavailable input,
supply it in the authorized view (such as the suite's `tests/public-inputs.md`).
If it needs a producer, schedule that prerequisite instead of expanding the
writer's scope. Use current file contents as the basis for the edit.
When submitting an edit for verification, cite a confirmed net change.
If a queued change appears to have landed outside Kvist, do not ask the agent
to make a token edit. Verify the exact named cases and review the diff first.
Identify a remaining failing assertion in the retry guidance, or explicitly
reconcile the superseded work through the reviewed task plan. A passing
historical result or a report of "already implemented" is not a completion.

## Plan the phases and evidence

Give each phase a starting point and a deliverable it can produce from its
own view:

| Phase | Name in the brief |
| --- | --- |
| `implementation` | Local code entry point, behavior to preserve, and the component fixture and assertions. |
| `contract-test` | Published signature or full CLI invocation, how to construct public inputs, exact named cases, and observable results. Do not rely on private fixtures or implementation source. |
| `source-review` | Changed source symbol or precise excerpt to inspect, and the named public cases and fresh results to compare. Do not send the reviewer looking for intent documents. |
| `security-audit` | The specific trust or effect boundary, relevant source or test evidence, and the failure or denial case to inspect. Record gaps rather than assuming a pass. |
| `compliance-review` | Exact intent clauses, the independent implementation observation, and current verification evidence. Report unsupported clauses and discrepancies without reading source. |

A completed report is not a clean verdict or acceptance. A missing fact or
stale evidence calls for the missing input or fresh verification, not an
invented product decision. Discrepancies requiring arbitration should pause
dependent work rather than be rewritten as passes.

Each phase depends directly on its predecessor within the item. Use the
public delivery ID (`item`, or `id` for an ungrouped task) for CLI selection,
status, logs, decisions, and recovery. Each phase has its own durable brief
under that shared identity.

Tasks with named regressions normally need a confirmed net edit before
verification. Review phases instead name the boundary to inspect, the
evidence needed (including failure cases), and how to report gaps without
claiming a pass. Shared formatting, lint, build, and suite checks do not
replace those phase-specific outcomes.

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

Set up the target registration and suite entry as prerequisites to scheduling
the first contract-test phase. Do this from the outer checkout: the implementation
sandbox cannot create that external entry, and the independent writer sees it
as `tests/contract.rs`, not by its host path. Give the writer the downstream
signatures, required fields, invocation, and exact fixture inputs needed to
exercise the public behavior. Its author starts with the existing suite.
Use `tests/<file>` aliases for reads and searches within the selected flat
suite; do not pass the absolute verifier path to the broker.
For behavior that requires a real outer Linux host, keep those assertions in
the component's approved host lane and retain that evidence separately. For
example, Galla's `kvist-contract` suite checks network profile admission with
`cargo test --offline --locked -p kvist-galla --test kvist-contract`. Use
`just test-galla-host` on an outer Linux host for runtime isolation evidence;
the sandboxed contract-test verifier cannot launch another Galla.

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

## Before starting a batch

Read the preview as if it were the only handoff. Could each phase take a first
action and recognize when to stop without reading chat, inspecting a peer, or
inventing a contract? Check that each locator resolves; each required file is
already available or has a prerequisite producer; and each named test can
run in the right lane and tell the intended result from the old one. Then use
`kvist task next COMPONENT` to confirm what will run. For a revised or
unfamiliar queue, run one delivery item first and inspect its evidence with
`kvist task log COMPONENT TASK_ID`.

If execution stops, distinguish **no inference** (missing input, stale
approval, or a startup context rejection) from **inference without progress**
(repeated inspections without an edit or a specific blocker). Fix the
prerequisite in the first case; tighten the starting point and expected
evidence in the second. Treat capacity rejection, even after inference, as a
[runtime issue](runtime-selection.md#protected-task-retries-and-failure-recovery),
not a reason to lengthen the brief. Retain prior attempt evidence when
revising a task.

## Local manual draft

`kvist task plan COMPONENT --import FILE` skips model drafting. Add
`--review-exception 'reason'` only for a deliberate, exact-plan review
exception; it also works offline without an architect model. A draft can
contain up to 16 ordered work items. It does not contain a whole queue,
timestamps, status, acceptance or recovery fields.

For a Rust component with an existing `src/status.rs` renderer and a
`REQ-EMPTY-QUEUE` requirement, save this as `draft.json`:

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
    "regression_tests": ["status::empty_queue_has_distinct_message"],
    "implement_code": {
      "description": "Start with the empty-state branch in src/status.rs. Add a renderer test for an empty queue and a pending task waiting on a blocked prerequisite with a recorded reason. Change text rendering only.",
      "expected_outcome": "An empty queue prints 'No tasks queued'; a nonempty queue with no ready work keeps the existing blocked message.",
      "required_read_paths": ["src/status.rs"]
    },
    "contract_tests": {
      "description": "In tests/contract.rs, add status::empty_queue_has_distinct_message. From a test project with a storage component, run kvist status storage --format text first with an empty queue, then with a pending task waiting on a blocked prerequisite with a recorded reason.",
      "expected_outcome": "The empty queue prints 'No tasks queued'. The blocked queue reports its blocker and does not print the empty message.",
      "required_read_paths": ["tests/contract.rs"]
    },
    "source_review": {
      "description": "Start with the changed renderer branch and status::empty_queue_has_distinct_message. Check that the two fixtures differ in readiness rather than in rendering configuration.",
      "expected_outcome": "Record concrete findings with source excerpts and the current named public test result; note any missing evidence."
    },
    "security_audit": {
      "description": "Inspect how the changed renderer handles queue-derived text at the terminal boundary, including whether the blocked branch changes its treatment of control characters.",
      "expected_outcome": "Record findings and coverage gaps with source or test evidence for that boundary."
    },
    "compliance_review": {
      "description": "Compare REQUIREMENTS.md#REQ-EMPTY-QUEUE against the independent implementation observation and the current result of status::empty_queue_has_distinct_message.",
      "expected_outcome": "Record whether each display case is supported and identify any discrepancy."
    }
  }]
}
```

In an import, `depends_on` takes public delivery IDs for existing or earlier
drafted work; the planner translates those to earlier phase IDs in the YAML.
Set `required_read_paths` on the individual authoring phase, not the item.
The item's `regression_tests` names the public contract cases; describe the
component fixture and assertion in `implement_code.description`. Use optional
`document_edits` entries with `path`, unique exact `before`, and literal `after`
when a clause needs to be added or revised. The planner verifies new locators in the
candidate documents. Use unique Markdown headings or visible labels such as
`REQ-ID:` and Blad's `7. **R-007 Omission of vertical scrollbar:**`, not text
inside a code block.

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

See the [Root Contract](../ROOT_CONTRACT.md#change-and-compliance-rules) for
authority and review rules, the [architecture](../ARCHITECTURE.md#cross-cutting-policies-and-security)
for artifact ownership and traceability, and the [Blad queue](../blad/TODOS.yaml)
for the source, diff/log, and viewport phase examples.

The checklist draws on [INVEST](https://agilealliance.org/glossary/invest/) for
small testable work, [Given/When/Then](https://cucumber.io/docs/gherkin/reference/)
for concrete examples, and the [Scrum Guide](https://scrumguides.org/scrum-guide.html)
for a shared Definition of Done. [Long-running agent harnesses](https://www.anthropic.com/engineering/effective-harnesses-for-long-running-agents)
and [separate planning and evaluation](https://www.anthropic.com/research/harness-design-long-running-apps)
inform the bounded handoff and independent-review design. These are engineering
precedents, not a standards-conformance claim.
