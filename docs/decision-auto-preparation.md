# Decision auto-preparation

When a task pauses for a decision, Kvist prepares the decision
before asking the user anything. The operator should never have to
run `kvist decision … options` first, wait for it, and only then
decide. Options are generated at the moment of the pause, assessed
for whether they are worth a human ruling, and — when the architect
can remedy the pause without one — pushed back to the developer
with guidance, or converted to `blocked` when there is no real
decision. Only genuinely human-worthy pauses wait for the user.

## How it works

1. **Pause.** A developer or reviewer surfaces a decision; the host
   transitions the task to `awaiting-decision` and retains the
   evidence (proposal/review companions under
   `.kvist/authoring/proposals/` or `.kvist/continuous-reviews/`,
   plus an attention brief under `.kvist/attention/`).

2. **Auto-preparation sweep.** After the run's operation lock is
   released, a sweep prepares every `awaiting-decision` task in the
   component:
   - If no option catalog exists for the task's current capture
     revision, options are generated through the same path as
     `kvist decision … options` (deterministic manifest-path
     options first, then the architect). The catalog is persisted
     under `.kvist/decisions/<identity>.options.{json,md}` and is
     byte-identical to a manual `options` run.
   - The architect then assesses whether the pause is a genuine
     human decision (phase `decision-assessment`), once per
     capture revision, and the verdict is stored as a signed
     record at `.kvist/decisions/<identity>.assessment.json`.

   The sweep is best-effort: a failure for one task is reported as
   a diagnostic and never fails the run that produced the pause.
   The task stays `awaiting-decision` and `decision … options`
   remains available on demand.

3. **Verdicts.**
   - `human` — a real tradeoff only the human can settle. The
     pause is kept; options are already available in
     `kvist decision … show`.
   - `remediable` — approved intent or project facts settle the
     direction. Bounded guidance is recorded at
     `.kvist/decisions/<identity>.guidance.json`, the task returns
     to `pending`, and the next dispatch carries the guidance as
     an architect handoff (`ARCHITECT_HANDOFF.json`). The guidance
     is consumed once: a later pause on the same evidence is
     assessed afresh rather than re-issuing the same direction.
   - `not-a-decision` — the pause was spurious or factual; no
     choice exists. The task converts to `blocked` with a recorded
     reason, so it is inspected as a failure (`kvist status … TASK`,
     `kvist recover … task …`) instead of decided.

   Review phases (source review, security audit, compliance
   review) are never auto-remediated: their arbitration requires
   human authority by design. Options are prepared; the pause
   always waits for a human.

4. **Loop guards.** The assessment is keyed by the capture
   identity (queue, intent documents, and root constraints), so
   it runs once per revision. Remediation guidance is consumed on
   first use. A task that re-pauses after consuming guidance is
   assessed again only if its inputs changed; if the architect
   again returns `human`, the pause waits. The sweep never
   auto-applies a plan, never edits intent or queues beyond the
   `pending`/`blocked` transitions described above, and never
   re-runs the developer.

## What the user sees

`kvist decision … show` reports `options_generated` and
`worth_user_attention` from the stored assessment when one exists
(`assessment: {verdict, reason, applied}` in `details`), falling
back to the facts on record otherwise. `kvist decision … options`
and `options --all` remain for regeneration after inputs change;
`options --all` reports `remembered` vs `generated` per task.
`kvist decision … dismiss` still previews returning a task to
`pending` for pauses the user wants to drop.

## Failure behavior

Any error in generation or assessment leaves the task
`awaiting-decision` with its retained evidence intact. The user
can generate options manually, discuss, or dismiss. Nothing is
auto-applied and no decision is inferred from a failed assessment.

## Blocked tasks: batched triage, not assessment

A blocked task is a failure, not a decision, and gets no
options and no per-task assessment. After the operation lock
drops, a triage sweep handles blocked tasks in batches:

1. **Fail fast.** Each blocked task gets a deterministic
   signature from its retained `blocked_reason` — the failing
   command, the sorted failing case names, or a diagnostic
   class. Self-describing classes (environment, missing named
   case, missing input, intent) are recorded once under
   `.kvist/triage/` and left blocked, without a model call.
2. **Cluster assessment.** Only signatures shared by at least
   two blocked tasks — or remaining when a component pass
   drains with no ready work — are assessed, once per
   signature, with one architect call per cluster. Verdicts:
   `actionable-guidance` reopens the cluster's non-review
   tasks to `pending` with consume-once guidance (delivered
   as an architect handoff on the next dispatch); every other
   verdict (`environment`, `missing-named-case`,
   `missing-input`, `intent`, `human`, `no-action`) leaves the
   tasks blocked with a signed record, so unchanged evidence
   is never re-assessed.

Triage never generates options, never applies a plan, never
edits intent, and never re-dispatches a task. Review phases
are triage-only and never auto-reopened. A sweep failure
leaves blocked tasks untouched.
