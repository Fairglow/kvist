# Runtime selection and ownership

The approved architecture is [ADR 0015](decisions/0015-shared-runtime-and-run-inspection.md).
Sav is the shared headless runtime library. Skott is its interactive/headless
workspace client and independent run inspector. Kvist/maerg owns protected task
authority, workflow and canonical evidence; Galla enforces approved effects.
Skott links Sav, not the `sav` executable.
Its native workspace tools and deliberately separate dependency-acquisition
boundary are described in [Native agent toolkit](agent-toolkit.md).

## Select a backend, not a different source of truth

| Backend | Loop owner | Suitable use | Authority |
| --- | --- | --- | --- |
| Native Ollama / llama-server | Shared Sav native runtime with host integration | Interactive/headless workspace work; protected Kvist authoring through its broker | Host-supplied tools and separately enforced grants |
| External coding agent | Selected CLI owns its internal loop; Sav supervises the complete process | Explicit opaque-agent execution | Explicit outer execution boundary; never inferred from provider flags |
| One-shot command | No first-party tool loop | Diagnostics and bounded prompt execution | Explicit acknowledged process execution |

Model transport, agent driver and effect enforcement are separate choices.
Copilot/Gemini catalog discovery through ACP does not make those agents native
model transports. An opaque external agent must not be wrapped inside the
native model/tool loop. Tool requests, provider output and permission switches
are never authorization.

Protected task authoring must reject a backend that cannot satisfy its broker
contract. Do not replace `kvist task run` with the workspace shell merely because
both can use a sandbox. Skott's workspace and maerg's protected component grants
are deliberately different.

## Shared configuration

Sav owns typed provider/profile resolution, bounded discovery, qualification and
atomic persistence. Skott and Kvist bind the same profiles rather than maintain
copied model definitions. Application bindings, UI preferences, tool policies
and task approval remain local to the application.

A provider instance identifies an endpoint or executable. A profile identifies
the provider-facing model and supported settings. Discovery is a time-bound
observation, not an approved configuration or guarantee of future availability.
Advertised, tested and enabled capabilities remain distinct.

Explicit task selections are resolved once per attempt. Loaded-model preference
is an interactive convenience and must not override a pinned task binding.
Configuration loading never implicitly starts a provider, performs billable
qualification, installs tools, or grants process/network authority.

## Interactive and batch operation

The same native mechanisms support both terminal and unattended operation.
Skott headless workspace execution retains its required private journals and
does not acquire an unconfined host fallback. Maerg retains its protected broker,
dependency phases, verification and human finalization.

`sav` remains a small diagnostic/setup/supervision client. Its continued
existence does not imply a second first-party native engine.

## Protected task retries and failure recovery

`task run` without an ID asks `Run suggested next task ...? [Y/n]`.
ENTER accepts; `n`, EOF or cancellation declines without execution. The shell
asks before opening its working stage. Streamed task execution has no competing
spinner, so prompts, retry notices and provider output cannot be overwritten by
cursor animation. The elapsed time formerly shown by the spinner included time
spent waiting for confirmation; it was not model execution time.

Inference retries transient socket failures, transport
watchdogs and HTTP 429/500/502/503/504/507 automatically. The pinned native
profile's `max_attempts` includes the first request (default 3, allowed 1-32);
`retry_base_delay_secs` and `retry_max_delay_secs` set the exponential schedule
(defaults 2 and 30 seconds). Each delay is jittered between half and all of the
capped schedule. Explicit command-endpoint profiles use those defaults.
Each retry reports phase, selected model/endpoint, failed attempt, cause, wait
and remaining task time on stderr and in the `*.events.jsonl` journal.
No logging flag or further confirmation is required to continue. Streamed
progress is provisional until the complete response validates: transient stream
failures report that partial output is discarded before retrying. No incomplete
tool proposal is executed.

Requests and backoff consume the same approved role `timeout_seconds`; retries
never extend it, reset cumulative token charges or change authority. A request
can exhaust the remaining budget before all permitted attempts run. Increasing
role limits or changing the registry requires reviewing the effective policy
and running `kvist task approve-policy` again. Cancellation, malformed responses,
invalid configuration and recording failures stop
without retry. Tool effects, verification commands and entire tasks are never
automatically replayed: an interrupted operation may already have changed files.

Protected task startup does not require serving-capacity metadata. The optional
probe has at most one second or 10% of remaining task time, whichever is smaller.
A configured native `context_limit` is a fallback, not an override. Missing capacity,
an unsupported metadata route or a transient failure produces a warning and a
`capacity_unavailable` event, then inference proceeds. Invalid metadata,
authorization failures and cancellation still stop explicitly. Inference retains
its own retries; optional metadata consumes none of those generation attempts.

Unknown capacity with no configured hint uses a **provisional local working
budget**, not an inferred server limit: the larger of 65536 and estimated
initial input plus output reserve plus 8192 tokens of history headroom, capped
at 1048576. The provisional output reserve is configured or 8192. Explicit
command-endpoint profiles retain their
existing 8192-token local context and 1024-token output reserve without a probe.
If estimated initial input, reserve and headroom exceed the provisional ceiling,
startup fails explicitly rather than silently dropping headroom or input.
When the first valid model response requests tools and capacity is still
unconfirmed, Kvist probes the same model once more within the same time bound,
even if startup used a configured hint.
Confirmed capacity updates the current conversation and live display; an
unavailable probe leaves the fallback in place. The run journal
records the result as `capacity_refresh`. Kvist does not reuse capacity from
another attempt. For native protected authoring, Kvist warns below 65,536
tokens and identifies whether the value came from the provider or the selected
registry. This is a recommendation, not an override or a hard minimum: fix an
incorrect hint in the selected registry, or use a larger serving window or
another model if the provider actually reports a smaller window.
The provider can reject a request exceeding its actual window. Set the shared
profile's `context_limit` to the actual per-request serving window for predictable
compaction; context size does not measure throughput or predict prefill duration.
Skott's separate workspace startup still requires configured or discovered capacity.

Protected test and implementation tasks start with an 8 KiB escaped
message-text budget; provider tool schemas and protocol framing are separate.
Write `context` in `TODOS.yaml` as a short set of task-specific facts and add
exact intent locators to `requirements`. The host validates the full queue
but initial instructions name only the selected task and the read-only
document map. The model can read `TASK_BRIEF.json` for the selected definition,
prerequisite observations, and clause locators. It can look up clauses by line
range or literal search. Artifact size does not enlarge the initial prompt.

Independent reviews also start small: a source or test path map, or links to
intent and observations for a source-blind comparison, with concise
verification metadata. They can ask for literal matches or exact line ranges in up to two
bounded follow-ups.
Larger model windows do not increase the initial evidence budget. Name the
first file or fixture in the task and cite exact requirement locators to make
the evidence easier to find. Cancelling a review stops scheduling and leaves
the reconciled task pending for an explicit rerun.

For completed llama-server requests, the CLI and embedded detail show
available prefill time/rate, cache reuse and generation time/rate. The
diagnostic journal preserves the provider measurements beside the request's
model and reasoning effort. Local history compaction reports host preparation
time separately. Missing provider metrics remain unknown, and no server
process is started, stopped, or polled for these measurements.

### Response-byte limits and slow local models

The reported 2026-10-29 23:31 attempt failed at the **65536-byte HTTP response
limit**, after reaching inference, not at serving-capacity discovery or the
8192-token generation reserve. A streamed response contains repeated JSON/SSE
envelopes, tool fragments and possibly reasoning; short visible text does not
mean a small wire response. Increasing `response_reserve` alone does not solve
this failure and may increase response bytes further.

Protected authoring has no whole-task time limit unless the role specifies
`timeout_seconds`. The former 7200-second default measured total elapsed time,
not tool inactivity or file changes. Explicit timeouts remain hard and cover
authoring and repair. Tool-free reviews still default to 7200 seconds.
Kvist guides stalled authoring toward a focused next step after 15 minutes
without a confirmed change; if the pattern persists it can refresh model
context without starting a new task. Working files and evidence remain in place.

The default response-byte limit is **16777216 bytes** (16 MiB).
The same byte setting bounds each sandbox effect's combined stdout/stderr and
the retained redacted agent log, not the whole diagnostic journal. Independent
HTTP-header, stream-record, tool-payload and journal-record bounds remain.
Sandboxed authoring effects have at most 30 minutes per dispatch. Directory
listings have a short scan deadline and entry limit; narrow the path if they hit
either bound. The standalone/embedded Skott workspace uses its own native tool
and sandbox limits. Startup prints and records the applicable task, request,
effect and byte ceilings before inference.

The separate shared native profile deadline defaults to 7200 seconds and
accepts 1–86400. Requests use the smallest applicable limit: profile deadline,
remaining approved task time, and transport ceiling. Explicit older values,
including previously generated `timeout_seconds` values and
`max_output_bytes = 65536`, are preserved. Remove an existing role timeout if
you want authoring to use only the independent operation limits, then reapprove
the execution policy. Old approvals that bound the implicit timeout also need
reapproval.

To opt into a hard two-hour task deadline for the architect role, edit the
configuration source reported by `kvist agent list`, retaining its selected
profile:

```toml
[agent.roles.architect]
profile = "YOUR_EXISTING_PROFILE"
timeout_seconds = 7200
max_output_bytes = 16777216
```

In that profile's shared registry, preserve its endpoint/model and set
`deadline_secs = 7200` if it currently has a shorter explicit deadline.
Set `context_limit` only to the actual **per-request serving window**; do not
guess it from the model's advertised maximum or treat it as a speed setting.
Leave `response_reserve` unchanged unless generation is actually truncated.
The cadence watchdog remains independent (default 30 seconds between meaningful
generation progress); change it only with evidence of a cadence failure.

Review the effective policy, then run `kvist task approve-policy`. Inspect
`kvist task log maerg shared-runtime-compliance-review` and retained effects.
If the attempt is resolved and the component is current, deliberately reopen
and retry with `kvist task transition maerg shared-runtime-compliance-review pending`
and `kvist task run maerg shared-runtime-compliance-review`.
If intent is stale or evidence unresolved, use the recovery guidance below first;
do not delete evidence, clear fences or claim no effects merely from a failed response.

**Review correctness is separate from runtime capacity.** The model's statement
that an earlier comparison exists is not evidence that a fresh independent
review occurred. The current generic protected task path materializes local
intent and `IMPL.md` and offers authoring tools; it does not orchestrate a
source-only documenter followed by a separate source-blind comparator, nor
materialize an arbitrary report just because its path appears in task context.
Raising limits cannot establish that independence. Keep the existing review
task's sign-off unresolved until those separate contexts produce current,
durable observations/comparison for human arbitration. Do not repair this by
granting agents writes to intent, queues, `IMPL.md` or canonical evidence.
Prefer a focused review scope with exact evidence revisions over another
full-document inference; selected intent is not silently truncated to save time.

The transport's historical "slot allocation" error actually measured time until
HTTP response headers, not provider slot ownership. The streaming header
watchdog remains bounded, but unary generation and metadata GETs now use the
complete caller request deadline. A slow metadata response can represent model
loading/switching, a blocked route or a stalled server; free inference slots do
not prove that metadata is responsive. Provider logs are needed to distinguish
these causes. A shared role binding can also select a different model from the
shell's convenience model: execution reports the actual role and model.

An ordinary exhausted or persistent failure returns nonzero and records
`blocked`, the underlying diagnostic, attempt identity and inspection commands.
Read its log with `kvist task log COMPONENT TASK`, inspect retained effects, fix
the cause, then deliberately return it to `pending` with `task transition`
before starting a new attempt. A successful implementation remains
`in-progress` pending the reported exact `task finalize ... accept` command.
Multi-task selections stop there or at a decision/failure; they do not call it
completed or silently proceed. `task next` refuses unresolved attempt evidence.

If failure evidence or the final queue update cannot be persisted, the error
reports both the original cause and the persistence problem. Completion is
unconfirmed; inspect the retained journal rather than deleting the fence.
`task recover ... --disposition execution-did-not-start` is only for
host-authenticated runner-descriptor failures proving no launch/write exposure;
missing model turns or diagnostic logs alone cannot establish that proof.

For the reported 2026-10-28 Maerg incident, the saved journal contains
`run_start`, `profile_selected`, then `run_end: failed`; the trajectory has zero
turns and the canonical attempt has only `prepared`. The files end about
15 seconds after the run began. The incident-era capacity-discovery call had
no retries; later source added a retry loop but still retained the hidden GET
header limit. The repair preserves the old evidence and does not mark its
`shared-runtime-compliance-review` task complete.
After reviewing the evidence and any current intent staleness, a human can
explicitly abandon that attempt, without claiming rollback or no execution:

```sh
kvist task finalize maerg shared-runtime-compliance-review attempt-0001 block \
  --reason "Abandon failed capacity-discovery attempt after reviewing retained effects; completion is not certified."
# Review the changed intent before accepting it:
kvist component accept maerg
kvist task transition maerg shared-runtime-compliance-review pending
```

Explicit block finalization and log inspection permit otherwise valid stale
intent. This avoids a circular gate: acceptance remains fenced by an unresolved
attempt, but rejecting it does not require accepting changed intent first.
Rejection retains the evidence and effects even when result digests drifted.
It requires the latest exact task/attempt and a nonblank reason, never commits
changes, and cannot bypass explicit recovery fences or active operation locks.
If its evidence append is interrupted after the blocked decision is stored,
repeat the same block command and reason to finish recording. A stale component
still cannot run, accept a task result or transition back to pending until
its intent is reviewed and accepted. Acceptance reports remaining blocked tasks
rather than claiming they became current.

Recovery gates distinguish authority from task status:

| Operation | Valid tracked component states |
| --- | --- |
| Ordinary transition | Current or blocked; dependency/reason checks still apply |
| Log inspection, explicit block, stale-lock cleanup, authenticated no-launch recovery | Current, blocked or stale |
| Task execution, selection and result acceptance | Current only |

Unlock never clears an attempt fence or removes a live owner's lock, even with
`--force`. If it removes a stale lock but unresolved evidence remains, the
failure explicitly reports both facts. No-launch recovery still checks the exact
authenticated approval, scope and queue; it does not accept changed intent.
Missing, invalid, unsupported and untracked artifacts remain errors, not reset
opportunities. Unknown effects or broken/unauthenticated recovery evidence need
human arbitration; no blanket force-reset or universal crash recovery is claimed.

Awaiting-decision transitions retain their nonblank reason in both queue and
audit records. After deciding and accepting any changed intent, explicitly
return the task to pending or in-progress. Blocked guidance similarly reopens
with `task transition COMPONENT TASK pending` without `--reason`; it does not
silently execute the task.

Both finalization dispositions name the latest exact task/attempt and reject
conflicting decisions. Acceptance stores the completed queue decision before
appending final evidence. If that append is interrupted, repeat the same
`task finalize COMPONENT TASK ATTEMPT accept` without `--commit` to finish
recording, not task execution; an identical repeat does not change timestamps or
duplicate the event. Existing commit-pending recovery remains separate.

Use the rebuilt/reinstalled binary for a new run. Review any stale intent before
`component accept`; do not accept it merely to bypass a gate. A different
next-ready task never establishes the preceding task's completion.

## Observation and control

Run owners append versioned live diagnostic records during execution.
`skott --attach JOURNAL` inspects those records without loading models or tools.
Without a terminal it prints a snapshot; `--follow` waits for appended records.
Closing inspection never terminates execution. EOF without a terminal
disposition is incomplete, not successful completion.

Controls are separate private local capabilities. Supply `--control SOCKET`
with `--cancel-run` or `--guide TEXT` to send an explicitly authorized request.
Queue acknowledgement is not model-context delivery. Guidance supplements the
existing task without changing approved intent, grants or accounting; executing
effects are not interrupted to steer. Cancellation cannot undo partial or
unknown effects. Neither logs nor a missing process authorize replay/resume.

## Frameworks and deferred integrations

The `rig-core` experiment was rejected and removed in
[ADR 0009](decisions/0009-brokered-model-transport-and-isolated-effects.md).
No Rig transport or agent runtime is part of the current dependency graph.
MCP, richer ACP execution and other agent frameworks require explicit adapters,
capability tests and host authority contracts before activation. They do not
replace canonical Kvist state or evidence.
