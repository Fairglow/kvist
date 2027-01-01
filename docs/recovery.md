# Artifact recovery

During `task run`, use the task outcome line, not the command exit code, to
tell whether a phase completed, was deferred, paused for a decision, or
blocked. A completed phase is not a published task or human acceptance.
If authoring succeeds but a contract assertion fails, the diagnostic names
the failing test and retains the full evidence. Shared-checkout runs stop
before starting more work in that case; a safely parked detached failure
allows independent tasks to proceed. Press `Ctrl+B` for the normal recovery
commands from Krona, or invoke them directly. A retained observer view
does not own the run, and a successful `status` does not imply that the
previous task run succeeded.

The [verified baseline and cleanup draft](../.kvist/proposals/RFC-0002/proposal.md)
would report holds, cleanup plans, and verification evidence through the same
Maerg route. A future read-only Krona view should show that evidence without
scheduling cleanup, waiving a check, or owning a run.

If verification produces a large transcript, follow `verification_log` in the
phase's attempt journal to the bounded redacted capture under the component's
`.kvist/logs/`. The journal itself records the command and verdict, not the
transcript. Kvist allows up to 8 MiB per task-phase journal, including older
journals with inline output. This bounds the cost of reading local evidence;
it is not a verifier output or model-context budget. An unresolved attempt
still needs explicit recovery: a timeout does not prove that earlier repair
edits were rolled back. On a later project-wide run, a component with
unreadable attempt history is reported and skipped; its queue and evidence
are left untouched.

## Stale component intent

Start with `kvist status COMPONENT`. If the requirements, contract, design, or
declared context changed intentionally, review the final diff and run
`kvist component review COMPONENT`. The architect starts with artifact
references and can request scoped excerpts. The receipt binds the entire
bundle, not the set of excerpts read. Inspect the advisory report, then run
`kvist component accept COMPONENT --review-ack RECEIPT_ID` to accept that
exact intent. If opting out of review for this bundle, record a deliberate
`--review-exception REASON` instead. Neither operation accepts implementation.

Check status again. Intent acceptance does not reconcile a stale run baseline
or an unresolved attempt; follow the separate recovery diagnostic.

## Retained continuous runs

`current` describes the artifacts, not whether `task run` can dispatch. The
overview calls out known run admission blockers. For example, **Checkpoint
blocked: unassigned task** means the queue parses, but item checkpoints cannot
attribute an unfinished phase to a delivery item. Inspect `kvist status
COMPONENT` for the phase ID. Assign it to the intended delivery lifecycle (or
define a separate lifecycle for independent corrective work), then review the
queue changes. Kvist does not guess which work and evidence belong together or
silently switch checkpoint policies.

If a public contract test is held, component status explains what must happen
before retrying it. For a behavior bug, keep the assertions and complete a
linked development correction. For a test bug in a detached run, have the
independent test writer correct the fixture without weakening the contract
and commit it to the publishing branch. Then run
`kvist task run COMPONENT TASK_ID` explicitly. That request is enough to
reverify the committed suite and named cases without a fixture approval
command or model edits. A bulk run does not authorize the replacement.

Check the exact failing case in the journal; it may belong to a different
task that shares the suite. For Galla, a nested request correctly returns
status 3 before reading stdin, while malformed input on the outer host
returns status 2. Check both lanes before treating such a failure as a runner
defect. If a fixture assumed the wrong lane and the fixed suite no longer
matches the retained digest, inspect the failed attempt and review the fixture
diff. In a shared checkout, preview the exact replacement suite with
`kvist recover COMPONENT contract TASK_ID --reason "describe the fixture correction"`.
Review both digests and apply the displayed approval. If the task is blocked,
return it to pending with `kvist recover COMPONENT task TASK_ID` first or
afterward. Run the task under the current approved execution policy. Kvist
reruns verification without authoring and keeps the original failure and
approved digests. A task reset or recovery approval alone does not clear a
hold. If any assertion still fails, the new failure is held normally.
Do not edit the journal or weaken an assertion to force a retry.

When status reports a changed task plan or a retained checkpoint, start with
`kvist recover COMPONENT run`. A **Recovery preview** means nothing has
changed yet. From a terminal, run the exact approval command shown. In the
Kvist workspace, type `recover COMPONENT run`, review the plan, and press
**y** to apply it or **Esc** to leave it untouched. If the editor fills in
the focused component after `recover`, keep that argument and type `run`.
For example, an
old `running` ledger with no prepared checkpoint can be closed if the
checkpoint scope is clean and its attempt evidence is reconciled. The next
`kvist task run COMPONENT` starts against the current plan once normal
admission checks pass. Previously completed tasks stay completed.

If `kvist status --unfinished` reports **Retained run needs checkpoint
recovery**, the queue can be complete even though the run was not finalized.
`kvist task run COMPONENT` retries finalization without replaying completed
tasks. Project-wide runs report a locally fenced component and continue
eligible peers. If the recorded baseline cannot be verified or current files
cannot be reconciled, use the keep-work preview below rather than editing
the ledger.

An eligible prepared checkpoint is published or recognized by its existing
commit ID; no tasks replay and no new commit is created. If the original
checkpoint cannot be applied, inspect and explicitly preserve any staged or
working-tree changes, then use `kvist recover COMPONENT run --archive` to
preview closing the run without publishing it. The same option can preserve
an unauthenticated regular ledger verbatim without trusting it. An approved
recovery keeps the original in the component's private `.kvist/run-recovery/`
directory and does not resolve or accept any task.

A held operation lock, unresolved attempt, or pending decision transaction
stops run recovery. Ordinary closure also requires a clean checkpoint scope.
Follow the diagnostic for that state; do not remove the ledger. `kvist task
recover` and `kvist task finalize` remain available for exact task attempts.

### Keep the current files or retry a task

- **Keep work:** `kvist recover COMPONENT run --keep-work` previews archiving an
  authenticated stale ledger that has no prepared checkpoint. It lists the
  staged and working-tree paths to review, including ignored review evidence.
  There is no separate changed-path cap. Use `--page 2` to see the next 50
  paths or set `--paths-per-page 1000` for a larger one-off view. Each page's
  approval binds all files, not just those displayed.
  Run recovery also binds retained attempt journals using the journal
  budget, not the source-file snapshot limit. If an older binary reports a
  write-scope file limit for a path under `.kvist-attempts/`, use a Kvist
  build with this fix; do not truncate or move the attempt.
  Exact approval starts a fresh paused run without staging, committing, or
  accepting anything. When `kvist task run COMPONENT` resumes, reviewed
  worktree changes are included in the next applicable checkpoint at the
  configured frequency. Mixed changes that cannot be assigned to one
  checkpoint group wait for component completion. Resolve any overlapping
  staging first; unrelated staging is preserved. Completed tasks are not
  replayed. If files changed after approval, or the retained ledger was
  created by an older version that disabled checkpoints, preview keep-work
  again to bind the current files to a Git baseline.
- **Retry a task:** `kvist recover COMPONENT task TASK_ID` previews returning
  one unfinished task to pending without accepting its result. Kvist selects
  the current unresolved attempt when needed and keeps all previous evidence.
  This resets the task, not Git or the worktree. If the retry needs clean
  files, first back up and set aside the changes you know are disposable;
  uncommitted changes may also be yours. Use `kvist status COMPONENT` before
  retrying. An obsolete run, a live operation, a pending decision transaction,
  or uncertain explicitly fenced execution still needs its own recovery. If
  both the task and the run need recovery, reset the task first, then preview
  normal run recovery or `--keep-work` against the updated queue.
  This also dismisses an awaiting decision without a model call or an intent
  change. Retrying on unchanged evidence may produce the same pause.
- **Retry all unfinished tasks:** `kvist recover COMPONENT task --all`
  previews one batch. Review the tasks returning to pending, including those
  awaiting decisions, and the tasks already pending. Completed tasks and
  prior evidence are untouched. A fenced task, ambiguous attempt, held lock,
  or pending decision transaction prevents application. If interrupted after
  approving, repeat the same approved command to finish; if it left a stale
  lock, use `kvist task unlock COMPONENT` first. Do not edit the recovery marker.

Keeping files is not accepting a task result. For a successfully executed
and verified attempt awaiting disposition, use the exact `kvist task
finalize COMPONENT TASK_ID ATTEMPT_ID accept` action instead.

When a protected Rust task is deferred before inference because
`cargo fmt --check` or the offline build fails outside its write scope, repair
the listed paths in their owning component or public contract suite. A
project-wide run may list ready tasks and dispatch no models if they all
share the same broken build input; changing models won't help. A
formatter diff or parse error is not a failed contract assertion. A pending
task deferred at preflight needs no task reset. If the failure arose after
authoring, follow the retained attempt's recovery instructions instead.
Preflight alone does not isolate edits left in a shared checkout; enable
detached shelves to keep unfinished task code out of that checkout.

Before spending another repair round, compare the first failing assertion
and command across attempts. If several tasks hit the same host prerequisite,
fix or run the supported lane once rather than asking every author to repair
the shared suite. Maerg's protected Rust suite is portable; the full-checkout,
native-provisioning and SSH-signing fixtures run in the mandatory
`tools/test-maerg-host.sh` lane. A missing prerequisite is not a pass.
Use the named outer-host case for Skott's hosted ACP UID and socket checks.
For an MSRV task, record the exact compiler alongside the named case's
result; newer stable results do not establish the floor. If a consumer cannot
find a required API in the admitted Rustdoc, check the exact producer
snapshot before retrying or changing the consumer.
For a repair agent, `VERIFICATION_DIAGNOSTICS.txt` is an exact virtual
`read_file` path, not a path that filesystem listing or searching can find.

For source review, request precise source lines or symbols and use the full
named Rust public test assertions and fresh results. The source reviewer
cannot read intent documents; the independent comparison phase can. A
missing excerpt, stale test result, or need to verify retained work is not
by itself a product decision. Do not make a cosmetic edit just to get a
retry through the authoring gate.

For a recovered shared-checkout verification handoff, rerun the task under
the current approved execution policy. There is no second consent step for
the handoff. Kvist always reruns verification; it does not replay authoring or
reuse an older pass. If component inputs changed, the retained files must
still match, the task must name regression tests, and retained public
assertions must be unchanged. If the task definition changed or the retained
evidence is insufficient, status gives the exact reset command; reset keeps
the files and journal. None of this reconciles a pending commit or a detached
worktree.

### Recover across the project

In Krona, ask to preview recovery or to recover all unfinished tasks. A
clear request to recover authorizes applying the native plan without asking
you to copy its hash. A request to preview does not authorize applying it.

In Bark or the CLI, run `kvist recover --all` to preview batch recovery for
every component.
Stale component operation locks (a lock whose owning process is no longer
running) are released automatically as part of the preview, so a component
fenced by a crashed owner can be recovered in the same batch; a live lock is
never touched and is reported under "Needs separate recovery".
reconcile each retained continuous run and return every unfinished task to
`pending` (ready), so you can start work on any, or all, of them. Review the
plan, then copy the exact `kvist recover --all --approve SHA256` command to
apply it. Either command can be pasted into `kvist shell` as printed.

The batch can finish an exact prepared checkpoint or archive an
authenticated, reconciled run, and it can return blocked, in-progress, and
awaiting-decision tasks to `pending` without accepting results, rolling back
files, or starting work. It never runs or accepts tasks, dismisses decisions,
or manually handles disposable shelves; a task that was awaiting a decision
re-pauses if its evidence is unchanged. Runs and tasks needing explicit
archive, keep-work, or other reconciliation are listed separately with their
scoped commands, along with components that cannot be inspected. If the
preview changes or only part of an application succeeds, run
`kvist recover --all` again to inspect what's left.

The preview never changes the queue or the ledgers. To apply it:

- In the shell, an interactive `y/N` question confirms the shown plan
  (a "no" cancels cleanly).
- `kvist recover --all --yes` approves the just-shown plan without asking,
  for scripts and non-interactive use; it revalidates the plan before
  writing, so a changed state still refuses.
- `kvist recover --all --approve SHA256` applies the exact displayed
  preview.

The same confirmation applies to the scoped task recovery, for example
`kvist recover maerg task --all` (also with `--yes`).

## Detached task shelves

Set `kind = "git"` in `[vcs]`, and set `detached_shelves = true` and
`commit = "item"` in `[task_run]`.
Finish any retained shared-checkout run under its original policy before
switching, then review and reapprove the execution policy. The option is off
by default; other commit frequencies use the shared checkout.

For projects that also require a clean publishing checkout, set
`require_clean_checkout = true` in `[task_run]` before reapproving. Only
unstaged content edits to existing component `TODOS.yaml` files may remain;
task definitions and prerequisites still need to match the committed
baseline. Commit reviewed changes, or preserve drafts in a separate
worktree, before dispatch. Kvist will report unexpected files but will not
automatically shelve operator changes it cannot attribute to a task.
Use a delivery task rather than a standalone shared-checkout phase.
After the publishing checkout is clean, preview
`kvist recover COMPONENT run --archive` to close a reconciled legacy run
without moving its ignored review evidence or changing its queue.

Commit the approved intent and required source and test inputs before
dispatch. Independent items use committed source without seeing drafts in
other private worktrees. Kvist automatically resumes compatible snapshots
and re-verifies them after disjoint changes to the target. If a snapshot is
missing, unsafe, or incompatible, Kvist discards it and reruns unpublished
phases as needed. Shelves have no recovery commands and do not appear in
status. Failed contract assertions and unresolved decisions still apply.
Detached compliance reviews leave the checkout's `IMPL.md` untouched. Find
the proposed implementation record alongside the attempt's review reports.

Kvist checkpoints verified work according to the approved commit frequency,
whether the work was resumed or fresh. It can finish an interrupted
publication when the exact ref, index, and worktree images agree. It does not
overwrite changed files or include unrelated staged work.

## Attempt journals for removed tasks

When project status reports unmatched retained attempt journals, preview
`kvist recover COMPONENT attempts`. Review the listed task IDs and journal
digests alongside any source/test changes. A journal that ends at `prepared`
does not prove that no effects ran. Apply only the displayed exact approval
after reconciling those effects. Kvist moves only the listed files without
replacing existing evidence, preserving their bytes in `.kvist/run-recovery/`.
It does not change `TODOS.yaml`, source files, Git, or the retained run.

If inputs change or archival is interrupted, preview again and inspect both
directories. After the unmatched journals are handled, preview the separate
`kvist recover COMPONENT run` operation. It may still require you to preserve
or commit intended staged, modified, or untracked checkpoint files.

## Dirty checkpoint baseline

Start with `kvist recover COMPONENT baseline`. If an older queue-only
acceptance left its previous `TODOS.yaml` in the index, Kvist can show the
exact index-only correction. Apply the printed approval command, or confirm
with **y** in the workspace. Nothing is committed, stashed, or written to
the worktree. This is separate from retained-run recovery.

If Kvist cannot verify that case, review the reported paths with Git and
preserve intended changes explicitly. If you have independently verified
that a staged entry is stale, not intentional, you can synchronize only
that entry with `git restore --source=HEAD --staged -- PATH`. No second
commit is needed for an already-published acceptance.

## Managed artifacts

`kvist repair` repairs managed metadata without asking you to edit YAML, TOML,
or Markdown. It does not repair arbitrary source code or certify recovered
intent. Repair never removes or merges task entries, even with approval or a
backup. If it cannot validate an entire replacement queue while preserving
every task, it leaves that queue untouched and reports the obstacle.

## Start with preservation

Run `kvist repair --dry-run`. Valid queues remain byte-for-byte unchanged.
Ordinary repair sorts/deduplicates set-like lists (including exact regression
tests and required reads), and stably orders otherwise-valid tasks so
dependencies precede consumers. It also fills missing timestamp metadata
without changing task status or accepted component revisions.
Without `--dry-run`, those unambiguous repairs are applied with a backup.

Other queue errors and malformed Markdown structure are also examined by default:

```text
kvist repair
```

Changes that require human judgment are proposals only. `--salvage` explicitly
requests the same default planning; it is no longer necessary. The plan reports
reconciled values and the assumptions behind them. Review the proposal, then
rerun the same options with `--approve` and the displayed
`sha256:...` token. Do not retain `--dry-run` when applying.

The token binds the project location, inspected originals and permissions,
backup location, replacements and reasons. A changed input invalidates approval.
One approved proposal never authorizes a different destructive repair.
In the interactive shell, type `repair ` and press Tab to see its options.
`repair --` also completes options; `-- ` with a trailing space is the normal
end-of-options separator.

## Recovery choices

| Problem | Available treatment |
|---|---|
| Unsorted/duplicate set lists; acyclic declaration order | Ordinary repair, with a backup. |
| Valid but noncanonical queue | Leave it untouched. |
| Valid timestamps in contradictory order | Salvage proposes moving update/completion forward, with exact old/new values and an explicit assumption. This reconciles metadata, not completion evidence. |
| Missing timestamp object or historical date fields | Ordinary repair with a backup, no approval. Preserve status, edges, known dates and authority; mark unknown history with `timestamps.recovered: true`. Missing completion stays null, even on a completed task. |
| Malformed supplied timestamp history | Propose an approved blocked recovery record; never invent completion or silently replace malformed data. Synthetic sentinels and `timestamps.recovered: true` identify unknown history. |
| Invalid IDs, text bounds, requirement locators or task kinds | Salvage trims surrounding text whitespace when sufficient; otherwise correct invalid entries manually or consider AI when the task inventory is verifiable. |
| Unknown task/top-level fields | Deterministic repair reports them without removing them. |
| Identical or conflicting duplicate IDs | Leave all entries untouched; resolve the identities manually. |
| Missing/self dependencies, cycles, missing lifecycle predecessors | Leave the queue untouched; resolve the graph manually without dropping affected tasks. |
| Null optional regression-test or required-read lists | Normalize to empty without changing other references. |
| Public-contract task has no named cases | Record the intended exact libtest case names from the registered external suite (including their module paths when applicable). Repair cannot infer the assertions; do not mark the phase complete. |
| Missing/contradictory status reasons | Preserve status; propose clearing an inapplicable reason or adding a truthful recovery blocker explaining the missing rationale. |
| Invalid component revision/revalidation metadata | Propose an explicitly stale, unaccepted draft. Salvaged queues require component acceptance before task selection. |
| Malformed queue YAML | Correct the reported syntax manually; repair cannot establish every task boundary. |
| Unsupported queue schemas | Use a compatible version or recover manually; repair never resets or migrates them. |
| Missing/malformed Markdown markers/headings, missing/duplicate/empty sections | Salvage preserves prose and fenced examples. Genuine missing content becomes valid but blocked recovery placeholders; subordinate headings count as section content. Unsupported versions require explicit reset. |
| Malformed TOML, unknown configuration values, bad encoding, oversized artifacts or unrecoverable Markdown | Non-queue artifacts can be reset to native drafts with backups. Unreadable queues require manual recovery. |
| A directory, link or special object at a non-queue artifact path | Approved reset moves the object intact into the backup unless it contains a queue. Link targets are not followed or changed. |
| Obstructing component parent | Approved clean slate quarantines the obstructing object and creates real directories for drafts. |
| Corrupt/unresolved journals or execution evidence | Ordinary repair refuses to orphan evidence. Clean slate can archive it only when no tasks would be lost; prior effects remain unknown. |

Reset an individual artifact:

```text
kvist repair --reset VISION.md --reset kvist.toml
```

`--reset` is repeatable and accepts only project-relative managed artifact
paths, never source, VCS, traversal, or backup paths. A queue can only be
reset if it is absent or provably empty and has no retained workflow state.
When resetting configuration, `--component-root PATH` chooses the replacement
component tree, for example `--reset kvist.toml --component-root src`.
Otherwise the reset configuration uses `.` to retain namespace components.

As the last resort:

```text
kvist repair --clean-slate
```

This proposes fresh root/component drafts, stale queues where none exist or
are provably empty, and quarantine of project-owned `.kvist` and
`.kvist-attempts` workflow objects. It refuses to replace populated or
unverified queues or to move directories containing a queue.
It preserves source and VCS files. Where `.kvist` itself contains a component,
its source is preserved and only known runtime manifest/legacy approval files
are archived. Global provider configuration and user-owned grants are not
silently modified. Fresh drafts grant no execution authority and are not a
reconstruction of stakeholder intent or independent implementation evidence.
Inspect retained effects before defining or replaying work.

## Valid but blocked drafts

Missing dates do not justify throwing away or downgrading a task. Run
`kvist repair`: absent timestamp metadata is filled automatically, with no
destructive options or approval token. Existing statuses, blockers, dependencies,
known dates, finalization references and component revisions remain unchanged.
Missing creation/update values use synthetic chronological lower bounds
(normally the epoch); missing completion stays null. A completed task remains
completed, not newly verified. `timestamps.recovered: true` means historical
dates are unavailable, not that synthetic values are observed facts.
Future transitions record real dates without clearing this provenance.

Malformed supplied dates may instead need a proposed conversion to `blocked`,
with null completion and synthetic recovery dates. This still requires exact
approval. Prior finalization references are cleared only by that explained,
approved conversion and remain in the backup.
After reviewing and accepting the component's intent, an explicit
`kvist task transition COMPONENT TASK pending` can resume the work. Real future
transitions update timestamps but retain the unknown-history flag.

Missing document content and reset drafts include a visible explanation and an
active `<!-- kvist-recovery-blocker: REASON -->` line. They pass structural
validation while status reports them as **blocked**, not invalid. Acceptance and
task execution cannot clear this gate. Resolve the placeholder's content and
remove its marker after review, then accept the changed intent normally.
Code-fenced examples of markers are inert. Only an immediate parent's contract
propagates component blockers; its private requirements/design do not. Global
project-intent placeholders also block readiness.

JSON recovery reports list these valid drafts under `blockers`, separately from
invalid artifacts and unapplied proposals under `remaining`. Component validation
reports structural `valid` and readiness `blocked` independently. Structural
recovery can succeed without granting execution authority.

## Optional AI fallback

When deterministic recovery cannot produce a valid candidate,
a native local model can propose a replacement without tools or live file access.
Select a native profile from the shared `.kvist/providers.toml` or user registry;
this does not require valid `kvist.toml`. Use a new JSON path with an existing real
parent directory, outside managed artifacts and workflow/VCS storage:

```text
kvist repair --ai repair-profile --proposal /private/directory/recovery.json
kvist repair --proposal /private/directory/recovery.json
kvist repair --proposal /private/directory/recovery.json --approve sha256:...
```

The first command stages a private, no-clobber proposal only. It displays the
complete old/new text and exact approval token; no managed artifacts change.
Inspect the frozen file before approving. The later commands **never invoke the
model again**. Source, context, proposal bytes, or choices changing invalidate
approval. Application uses the ordinary verified backups and evidence guards.
AI-authored documents remain blocked drafts; recovered tasks are blocked and
stale, with synthetic unknown-history metadata and no completion/acceptance
authority. Every AI queue replacement must preserve all task identities, kinds,
delivery items, dependency edges and verification references. This is checked
when staging and when loading the proposal. AI cannot certify or silently apply
its own proposal.

Inference is limited to eight targets, 64 KiB per target, 256 KiB per local context
and response, 8192 output tokens, and a shared 120-second deadline. The initial
request names the target and relevant artifacts without embedding them. It can
retrieve bounded excerpts of the frozen target, local intent, nearest parent
contract and root contract, never peer implementations. If the model cannot
recover enough authored data within those limits, use manual or deterministic
recovery. Explicit native capacity is honored; absent
capacity uses a provisional 32768-token bound without serving-capacity discovery.
Malformed/incomplete output, unsupported schemas, active/fenced execution and
exceeded bounds fail explicitly. If a queue's task inventory cannot be
verified, recover it manually. `--ai` cannot accompany approval, dry-run,
reset or clean slate.
`--dry-run --proposal PATH` can inspect an existing frozen file without writes.

## Backups and failures

Every application reports a private bundle under `.kvist-recovery/`, excluded
from component discovery. `originals/` contains exact file bytes with original
permissions, or intact quarantined objects. `manifest.json` records original
and replacement digests, operations, approval and progress. Regular originals
are copied, verified and synchronized before replacements begin.

If default storage is obstructed, choose unused private external storage:

```text
kvist repair --reset VISION.md --backup-dir /absolute/path/to/private-backups
```

Its parent must already be a real directory. Existing storage must be private;
recovery never follows backup links or overwrites conflicting storage.
Intact directory/link/special-object quarantine needs storage on the same
filesystem. `--backup-dir .kvist-recovery-alternative` provides a reserved,
discovery-excluded alternative inside the project. Each bundle also ignores its
contents in Git, reducing accidental staging of private originals.

Application is atomic per file, not across the whole project. After a partial
failure, the error names the retained bundle; the manifest and original objects
allow inspection of what happened. Request a new proposal for the remaining
damage rather than reusing an old approval or blindly replaying a task.
Progress is recorded after each mutation: an interruption or manifest-write
failure can leave the list behind actual changes. Inspect artifact bytes and
digests as well as the manifest before deciding what remains.

Configuration-independent inventory remains bounded: 64 levels, 10,000
directories and 10,000 entries per directory. Object snapshots allow 100,000
entries and 512 MiB; parsed artifact text is at most 1 MiB per file and 64 MiB
aggregate. Bound, permission, storage and inspection failures are explicit,
never a success report.
Directory exclusions in the project's `.gitignore` protect ignored scratch
worktrees from implicit recovery; the policy is included in approval binding.
Configured/selected component roots are still inspected under ignored
namespaces. A linked, non-UTF-8 or oversized `.gitignore` cannot safely define
recovery scope and is reported as an environmental blocker, not rewritten.

Live operations block changes. Stale or malformed operation locks are not
silently deleted: inspect the owning operation and use normal task recovery/
unlock when its prerequisites are valid. If old state cannot safely be
reconciled, `kvist init NEW_DIRECTORY` provides a separate clean project while
leaving the entire original project intact. No command can safely reconstruct
unreadable storage, missing meaning, or prove that unknown execution had no
effects.

Plain, JSON and interactive-shell repair use the same engine. Exit status is
nonzero while structural/discovery problems or unapplied proposals remain;
structural validity alone does not mean accepted, executable or compliant.
