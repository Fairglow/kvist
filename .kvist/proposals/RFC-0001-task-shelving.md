---
proposal_id: RFC-0001
revision: 1
status: accepted
target_component: maerg
---

# Branchless shelves for unfinished tasks

## Problem and recommendation

A decision pause or safely blocked phase should not make unrelated tasks
build against unfinished code, nor force the operator to clean up that code
first. Today Maerg can continue with eligible peer components and, in some
cases, with another task in the same component. In the latter case the changes
stay in the common worktree and checkpoint attribution may be deferred until
component completion. Git checkpointing is not task workspace isolation.

Use **stash semantics without `git stash`**: save work by public delivery
task, and resume it without consuming the saved copy. Start each participating
task in a private, detached worktree so parking never requires removing files
from the user's checkout. Preserve the journal and queue independently of the
shelf. Do not create topic branches, touch the user's stash stack, or rely on
the current branch name to identify which task to resume. Future topic
branches can select a target without changing the shelf lifecycle.

A repository-wide `stash push -u` can capture unrelated or sensitive
untracked files. A pathspec still does not establish ownership, and
`stash pop` can write conflict markers and leave partial effects in the
shared checkout. Checkpointing incomplete work on the user's branch exposes
it to other tasks. Private topic branches without private worktrees still
share the mutable checkout. Detached worktrees cost extra space and demand
explicit sandbox and promotion integration, but remove cleanup of shared
files from the pause path by construction.

## Proposed first delivery

Opt in per project for continuous and explicitly selected delivery-task runs
under automatic item checkpoints. Each public task keeps one workspace across
its serial phases. Standalone phases, other checkpoint modes, and existing
shared-worktree runs keep their current behavior. No retroactive capture of
pre-existing dirty files or interrupted attempts. A task that depends on
another still waits for the existing completion gate, including successful
publication in this mode.

| Event | Proposed behavior |
| --- | --- |
| Ready task starts | Materialize the committed target revision in the task's private workspace. Check the same effective execution policy and read-only dependency boundaries; do not copy dirty checkout files into it. If required inputs are only available as uncommitted changes, report the committed-baseline limitation; do not run against those changes implicitly. |
| Decision or reconciled local blocker | Save the bounded task-owned delta on a best-effort basis and authenticate its provenance, then mark the workspace parked. Independent tasks may run against their own baseline even within the same component. Cancellation or an attempt with uncertain effects stops dispatch and still requires explicit recovery. A broken or half-written shelf is not a successful pause. |
| Task is eligible again | If identity, definition, approved policy and base still match, resume in the private workspace. If the target advanced on the same branch, compare changed paths to the shelf and check whether controlled inputs changed. A provably disjoint delta can be applied privately to the new base and reverified. Never reuse verification tied to superseded inputs. |
| Overlap, changed intent or changed target | Preserve the original shelf and report why it cannot be resumed automatically. Leave the user checkout untouched. Require an explicit, revision-bound selection to review and reconcile in the private workspace or restart from the current approved baseline. Reconcile and restart do not resolve Sovra decisions or waive checks. |
| Restart | Archive the shelf and attempt chain; never delete the only copy. Preview and explicitly approve rerunning any earlier phases whose outputs will not be carried forward. Refuse restart if it would invalidate already-published work or completed dependants; send that case through normal task planning. |
| Task passes its gates | Publish only the validated item delta through an extension of the guarded local checkpoint transaction. A conflict leaves the workspace and shelf intact. Publication is not acceptance, and never pushes. Once publication and queue state are reconciled, remove only the private workspace owned by the operation. |

Status should distinguish `parked`, `needs reconciliation`, and a genuinely
fenced attempt, and identify the task and reason without displaying file
content. Distinguish queue dependency readiness from eligibility to dispatch
with a retained shelf. Reconciliation and restart use the same approval in
Bark, Krona, and headless invocation. No new command names are committed by
this draft.

## Authority and persistence

- Keep the canonical queue, decisions, approval, journals and review history
  under host control in the original project. Do not restore them from a
  shelf or mount their host write paths into a task. Treat the private
  workspace as a source projection, not a second Kvist project. Do not expose
  its source to contract-test authors or source-blind reviewers.
- Bind a shelf to the canonical project and worktree, public task and phase,
  exact attempt lineage, base commit and target ref, accepted definitions,
  effective policy, and verified path/mode/content inventory. Include
  task-owned additions and deletions as well as modifications. Provenance
  must come from the approved effect boundary, not just Git's dirty list.
  Do not admit ignored, linked, unowned, or out-of-scope paths.
- Save bytes before recording a completed park. Keep unfinished objects
  unreferenced by durable refs and let ordinary Git garbage collection reclaim
  them. Authenticate the receipt independently so expired snapshots and
  interrupted operations cannot be mistaken for a pristine start. Keep a prior
  shelf on a best-effort basis. Make retries either idempotent or explicitly
  fenced. Scope mutable Git operations to
  the private workspace or the existing compare-and-swap publication; do not
  run checkout hooks, user filters, or other unapproved external programs.
- The current checkpoint transaction assumes the result is already in the
  publishing worktree. Promotion from a private workspace needs a prepared
  landing record binding the pre- and post-state of the exact paths, queue,
  index and target tip. Bind and recheck canonical access metadata, which
  Git does not store. Verify before writing, commit only the owned delta,
  and preserve unrelated files, staging, refs and stash entries. If a
  concurrent edit or interruption makes landing uncertain, preserve both
  copies and fence; do not retry an overwrite automatically. Do not enable
  shelving until this recovery path is implemented and tested.
- The approval binding must account for the private projection; it must
  not be bypassed by substituting a checkout path. A changed execution
  policy uses existing reapproval before any further sandbox execution.

## Delivery and exit criteria

After explicit acceptance of this revision, prepare Maerg's requirements,
contract, design and task queue changes. Deliver in order: implementation
with white-box tests, independent public-contract tests, independent source
review, security audit, and independent compliance review.

Exercise two same-component tasks: the first writes tracked and new source
and pauses; the second verifies and checkpoints without seeing those changes;
the first then resumes against the new baseline. Cover disjoint and
overlapping changes (including additions, deletions and modes), explicit
restart with prior phases, stale approvals, tampered shelves, interrupted park
and publication, an external edit during landing, and cancellation with
uncertain effects. In each relevant case, assert that unrelated staged and
untracked files, the stash stack, other refs and attempt evidence survive.
No migration of existing attempts or auto-discard of any shelf is part of
this delivery.

**Disposition (2026-12-04):** The operator explicitly approved revision 1
(`sha256:65d25b03e34485071fe88c89933d8e4ddd755d167ec90384021afe79e854e83c`,
the draft before this disposition was added) and authorized delivery before
Forma is available. This is a bootstrap approval recorded in Git, not a
Forma review receipt, execution-policy approval, or permission to migrate
retained work.

The operator subsequently clarified that unfinished snapshots are expendable
and must not gain durable refs, and explicitly required canonical access
metadata to be bound and rechecked during landing and recovery.
Restoring an unfinished snapshot is best effort. It may be refused or
discarded if the exact saved permissions or a complete restore cannot be
established. A failed restore must not replace the active shelf or modify
the publishing checkout.

**Operator-approved follow-up (2026-12-08):** Checkpoint accepted queue
metadata under the approved detached run policy without publishing private
phase dispositions. Provide `kvist recover --all` to preview and approve
safe shelf reconciliation as a project-wide operation. Preserve compatible
work for fresh verification on the next run; list resets and leave
publication conflicts for separate resolution. Batch recovery itself does
not run or accept tasks.

**Operator-approved follow-up (2026-12-09):** Supersedes the manual shelf
recovery, restart, and status requirements above. Shelves are disposable
private execution caches. Automatically reuse or reverify compatible work;
otherwise ignore or discard it and rerun only unpublished work as necessary.
Never require shelf commands or use shelf presence, health, or cleanup as a
dispatch condition. Keep decisions, attempt history, approved verification,
and guarded publication independent of shelf retention. Resume and fresh
execution obey the same configured checkpoint policy.
