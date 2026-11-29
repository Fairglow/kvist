<!-- kvist-requirements-version: 1 -->

# Kvist Maerg Requirements

## REQ-NATIVE-CARGO-ADMISSION

Fetch/admission snapshots MUST select only bounded declared Cargo manifests,
locks and empty explicit/auto-discovered target placeholders, not recursively
inventory implementation/unrelated root subtrees. Unrelated sockets and files
are outside this snapshot; selected targets and metadata retain no-link/type
checks. Admission is read-only/offline and MUST NOT apply fetch-only origin
approval to already-cached source identities. Acquisition retains its strict
approved-source policy. Native registry alias configuration comes only from
bounded explicit request descriptors, not copied workspace/host configuration.

Canonical complete native-cache preparation MUST remain subprocess-free.
Git/alternate sources requiring resolver admission MUST use actual bounded
`cargo metadata --offline --locked --format-version 1 --all-features`.
Configured admission MUST use the closed network-denied native Galla topology,
private administrative home and read-only selected cache data, never host
fallback. Admission stages manifests/locks/empty targets, not build source,
executes no dependency build scripts, and preserves native errors.
Source-only authoring selection MUST distinguish catalogue readiness, required
native resolver admission and absent locks; it MUST NOT interpret a matching
receipt as current source readiness, provenance or content attestation.
The accepted native-cache bundle's advisory exception also covers this bounded
admission operation; independent reviews remain separate.

## REQ-NATIVE-PACKAGE-ACQUISITION

Package-manager execution MUST be supervised with explicit time/output bounds,
no automatic retries, retained native exit/timeout/I/O causes, and bounded
redacted inert diagnostics. Optional accelerators MAY be absent; a present
accelerator's failed operation MUST NOT silently trigger another installer.
pnpm MUST populate the persistent project-native store directly with a frozen
lockfile, not recursively copy the global store (including unrelated packages
or links). Required installation of project `node_modules` remains useful work.
This does not claim direct reuse of an arbitrary global pnpm store.
Focused tests MUST distinguish direct native store selection, no unrelated
source copy, preserved cached artifacts, optional absence and process failure.
This human-approved scoped bundle has an explicit advisory exception while
review receipts are unavailable; independent review does not imply acceptance.

## REQ-NATIVE-GO-OFFLINE-CACHE

Go preparation MUST reuse the operator's native module cache without copying
module sources into `vendor/` or generating application checksum inventories.
Explicit `GOMODCACHE` MUST be absolute; otherwise a bounded native `go env
GOMODCACHE` query selects it. Selection MUST reject parent traversal and resolve
existing ancestors of missing cache paths before checking broad-root authority.
Explicit host acquisition MUST invoke native
`go mod download`, without skipping it on a coarse application marker.
The combined regular `go.mod`/`go.sum` identity MUST remain unchanged across
preparation; changed input fails without deleting cached downloads or pretending
rollback. Native process calls MUST have bounded time/output and no retries.

Offline Go verification MUST mount only the module cache read-only at
`/workspace/go-modules`, use writable scratch for compiler cache/output, run
`go test -mod=readonly ./...`, and set `GOPROXY=off`, `GOSUMDB=off` and
`GOTOOLCHAIN=local`. Host credentials/configuration and home MUST NOT be mounted.
Verification MUST keep Go compilation concurrency within the existing runner
process ceiling without increasing it: serialize package compilation and use
two Go scheduling threads as a conservative native profile default.
Native catalogue checks MAY inspect declared module metadata and native
`ziphash`/extraction state without hashing all source files; they MUST NOT claim
exact transitive completeness or integrity attestation. Unsupported replacement
layouts MUST fail explicitly rather than broaden source mounts.

Focused tests MUST cover cache selection, no-copy preparation, lock drift,
optional empty graphs, missing native material and offline profile settings.
Real native validation MUST be distinguished from unavailable sandbox checks.
This human-approved Go backend has an explicit scoped advisory exception;
independent safety observation, compliance comparison and acceptance remain
separate.
The approved local Go, package-manager and configuration changes are scoped
exceptions to the shared Rust extraction's unchanged non-Rust baseline.
General shared-library consolidation of non-Rust backends remains deferred.

## REQ-NATIVE-RUST-LANGUAGE-CACHE

The default Rust language strategy MUST obtain its native source selection from
`roetter/CONTRACT.md`'s `rust::cache::home` and `sources` APIs. It MUST NOT
require or inspect legacy directory-export receipts, configuration or fences.
Its report MUST retain the native view's lock identity and counts. Read-only
mounts MUST expose only present native registry/Git data roots at the fixed
sandbox paths, never the entire Cargo home, host configuration or credentials.
Protected-task receipt gating remains a separate caller obligation. Explicit
directory-export APIs remain available independently.
Canonical catalogue results MAY supply readiness reports. Noncanonical graphs
MUST receive actual native offline source admission through the parent's helper
with the supplied sandbox configuration, never a recorded-admission shortcut
or configured-to-host fallback. Direct context-free inspection MUST refuse
noncanonical admission rather than infer host execution authority. The
config-aware strategy hook MUST preserve existing non-Rust enforcement.

Focused tests MUST use isolated operator-selected homes, prove path-only native
catalogues need no export receipt/configuration, and check optional data mounts,
incomplete catalogue reporting and invalid explicit home errors. They MUST NOT
manufacture Cargo package archives/checksum files or inspect real operator
interruption state. This human-directed integration has an explicit scoped
advisory exception; independent review and acceptance remain separate.

## REQ-NON-RUST-OFFLINE-CACHE-REUSE

Non-Rust offline preparation MUST preserve package-manager-native cache and
artifact semantics rather than fabricate Cargo-style per-file checksum
inventories. JavaScript readiness and mount identities MUST select the same
lock file as provisioning: pnpm first, then yarn, then npm. Generated Python,
JavaScript and Conan offline configuration MUST reuse identical regular files
without rewriting them; changed configuration MUST be replaced atomically.
Selected configuration links and special files MUST fail without writing
through them. Tests MUST cover manager precedence, unchanged reuse, repair of
changed configuration and linked configuration refusal.

Offline verification MUST inspect existing dependency material without
automatically invoking host installers or project lifecycle scripts. Missing
material MUST fail with explicit operator preparation guidance. Only the
operator-facing provisioning command authorizes host non-Rust installation;
selecting a sandbox is not host-installation authority.

User documentation MUST distinguish native stores, downloaded archives,
installed environments, materialization writes and current readiness limits.
It MUST NOT claim exact non-Rust package completeness, lock-drift detection or
transactional acquisition when only directory presence is checked. Native
package acquisition changes, including direct pnpm stores, belong to separate
provisioning work, outside this local preparation repair.

This human-approved cache-backed design bundle has an explicit scoped advisory
exception while intent-review receipts are unavailable. It is not acceptance;
independent source observation and source-blind comparison remain pending.

## REQ-FAILURE-DIAGNOSTICS

Failures MUST retain the underlying cause through domain wrappers, including
the affected path for filesystem/metadata failures and the original OS or
parser diagnostic when available. Validation failures MUST identify the
observed invalid condition (such as socket, FIFO, symbolic link, hard-link
count or excessive size), not only repeat the expected invariant. Recovery
guidance SHOULD state a safe next action without weakening isolation, deleting
operator data, exposing credentials or authorizing fallback.

Cargo context preparation and shared Rust resource inspection MUST satisfy
these diagnostics for source entries, manifests, lock parsing, metadata reads,
resource bounds and changed inputs. Preparation failures MUST NOT assert that
the runner is absent when no such absence was established. Configured Cargo
fetch failures MUST distinguish cancellation, timeout, capture overflow and
unsuccessful exit, report applicable configured limits/status, and retain
bounded captured diagnostics. Environment values explicitly allowed by sandbox
configuration MUST be redacted before bounding/sanitizing those diagnostics.
Existing exclusions,
non-link checks, bounds and configured-acquisition no-host-fallback behavior
MUST remain unchanged. Focused tests MUST cover special entries, linked paths,
metadata validation, malformed locks and missing paths.
This human-requested repair has an explicit local advisory exception while
receipts are unavailable; independent observation and comparison remain separate.

## REQ-SHARED-OFFLINE-DEPENDENCIES

Rust catalogue/provisioning/readiness MUST consume the common dependency
library, preserving frontend error domains and protected-task authority.
Explicit host provisioning and configured sandbox acquisition MUST remain
distinct: failure of configured acquisition MUST NOT authorize host fallback.
Non-Rust behavior remains unchanged until its backend is deliberately
consolidated and verified. This human-requested extraction has a local advisory
exception while receipts are unavailable; it is not acceptance.

Configured Rust acquisition MUST receive a bounded, self-contained snapshot of
the workspace and declared in-project path-dependency manifests, with empty
target placeholders sufficient for Cargo fetch. It MUST NOT copy host Cargo
configuration, credentials, component intent or implementation content, follow
links, broaden grants, build code or silently fall back to host acquisition.
Existing workspace/path-source discovery and bounds MUST be reused.
Approved alternate registry definitions MAY be generated from acquisition
policy, not inherited host configuration. Changed acquisition lock bytes MUST
fail before readiness publication. Native tests MUST exercise locked workspace
fetch with the installed enforcement boundary without downloading packages.

Protected readiness and Rust runtime preparation MUST honor shared native
readiness and active native-operation exclusion. Legacy portable-export fences
MUST remain untouched and MUST NOT block an independently selected native cache.
Tests MUST cover active operations, missing metadata and unchanged protected fulfillment
refusal. These human-requested repairs use the existing local advisory exception.
Configured acquisition MUST reject unsupported Git transports and unapproved
repository/revision bindings in local manifests and Cargo.lock before fetching.
Only exact approved canonical HTTPS Git repositories with immutable revisions
are supported there; native Git/SSH transports must not bypass proxy policy.
Standalone child authoring without root Cargo.lock or managed Rust state remains
supported with an empty native offline source view.
Kvist and Skott MUST reuse the selected native Cargo registry/Git data, not
create routine `.kvist/vendored` copies. They MUST mount source data read-only
and provide private writable Cargo administrative state without credentials or
host configuration. Acquisition MUST retain completed downloads in explicitly
granted persistent data roots; `cargo vendor` repack and blanket per-file sync
MUST NOT occur on this path. Missing material MAY require explicit useful fetch
or extraction work. Host cache changes are live inputs, not immutable snapshots.
Explicit `kvist vendor --force` MAY refresh native readiness, not erase an
operator cache or silently select host fallback. A custom vendored destination
remains deliberate portable export authority.
This user-directed simplification uses the existing local advisory exception.

## Shared registry configuration acceptance (ADR 0015)

Setup MUST persist shared profile references rather than copied commands.
Shared resolution MUST pin typed provider/endpoint/model/executable data and
bind it into source evidence. Role policy and protected-task authority MUST
remain maerg-owned, including refusal of external coding agents.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Purpose and scope

The root component provides the local headless Kvist maerg and CLI. It owns
project initialization, component-document validation, bounded discovery,
project status, durable task queues, task lifecycle, Kvist-specific role and
policy selection, sandbox integration, context selection, import/conversion,
and durable execution evidence.

The reusable provider runtime belongs to the child `sav` component.
Kvist consumes that component's public contract and MUST NOT make its provider
or implementation types part of Kvist's durable formats.

This document defines both implemented requirements and newly approved target
requirements. The current CLI contract remains authoritative for implemented
commands: in particular, `component accept` currently performs structural
validation and revision recording only. The review, intent-proposal, and
contract-verification workflows below are planned and MUST NOT be reported as
implemented until their queues, code, tests, and independent review are
complete.

## Stakeholders and concerns

- Human architects need explicit approval, attribution, and arbitration.
- Component designers need stable requirement and contract identifiers.
- Implementers need bounded local context and deterministic task selection.
- Consumers need contracts without provider implementation details.
- Security reviewers need explicit trust, process, filesystem, network,
  credential, and resource boundaries.
- Compliance reviewers need independently derived observed behavior.
- CLI users and automation need deterministic output and actionable failures.

## Functional requirements

The following stable requirement identifiers define the mandatory behavior of
the root component.

### REQ-SHARED-RUNTIME

Protected task startup MUST NOT require serving-capacity discovery to succeed.
An explicit native context limit MUST be a fallback hint. Each optional startup
or post-load metadata probe MUST take at most one second and one tenth of the
remaining task budget. Missing/unsupported metadata and transient availability
failures MUST produce visible, recorded diagnostics and permit inference using
the configured hint or a bounded provisional working budget, not an asserted
model capacity. A continuing protected task without confirmed capacity MUST
take one opportunity to discover the now-loaded model's capacity after successful
inference, even when a hint is configured. The runtime MUST visibly distinguish
below-recommendation capacity from an unknown window; it MUST NOT inflate a
configured or confirmed capacity to the recommendation. Cancellation, malformed
metadata, invalid configuration and recording failures MUST still fail.
The provisional budget MUST fit the complete initial request plus its output
reserve and history headroom, without dropping approved intent or increasing
approved wall/token/effect authority. Confirmed provider context rejection MUST
start a fresh conversation within the same protected attempt and budgets;
rejection without subsequent progress MUST remain an explicit blocker.
Task context MUST include only the selected task's authored queue definition,
not unrelated tasks or queue lifecycle evidence; the complete queue MUST still
be validated and bounded before projection. Startup diagnostics MUST distinguish
capacity discovery from inference and report estimated request size.
Protected test and implementation tasks MUST start with references to the
selected task brief and approved artifact snapshots, not their contents.
The exact authored brief and clause locators MUST be available on demand.
Resolved locators MUST identify the exact path accepted by the read tool.
Initial message text, including JSON escaping,
MUST fit an 8 KiB budget or fail with actionable guidance before inference; tool
schemas are accounted for separately. Exact clauses MUST remain available
through bounded read-only tools without expanding scope. Review evidence bundles
MUST retain their separate independence boundaries.
Protected-run diagnostics MUST distinguish provider prompt evaluation, output
evaluation, cache reuse, and local history compaction where measured. Unknown
measurements MUST NOT be presented as zero or guessed from total elapsed time.
Instrumentation MUST NOT manage the provider lifecycle or change execution limits.
For embedded Skott, the TUI MUST share the standalone model metrics, and
separately report task identity, task elapsed time, turns and harness phase.
This human-requested repair has an explicit advisory exception while receipts
are unavailable; independent observation and comparison remain separate.

Provider fixtures MUST handle capacity requests separately from generation
callbacks, so metadata cannot advance scripted tool turns or generation counts.
Invalid-capacity tests MUST exercise both router and standalone metadata.
The human-requested fixture repair has the same advisory exception and MUST NOT
relax task lifecycle, retry or no-replay assertions.

Delivered human guidance MUST renew model-generation attempts, without
resetting approved task wall/token budgets. Both shared-native and explicit
endpoint transports MUST clip individual calls to their independent deadline
ceiling rather than reject an otherwise valid multi-day task budget.

Protected authoring MUST NOT stop at an implicit generation-count ceiling.
The approved positive role timeout MUST bound the whole task, MAY span up to
30 days, and MUST remain unchanged by guidance. Individual sandbox effects
MUST retain the runner's 24-hour ceiling, clipped to remaining task time.
Changing role budgets requires the existing policy approval flow.
Tests MUST exceed the former 64-generation ceiling.
This human-requested repair has an explicit advisory exception while receipts
are unavailable.

Protected task defaults MUST allow two hours of whole-task execution and
16 MiB per model HTTP response, including streaming protocol overhead and
reasoning, rather than treating generated tokens as wire bytes. Explicit smaller
limits MUST remain effective. Output configuration MUST accept up to 16 MiB,
retain bounded evidence and runner capture, and reject larger values. Startup
MUST expose effective task time, per-request time and response-byte limits;
large streamed text deltas MUST be recorded losslessly as redacted UTF-8-safe
chunks within the existing journal-record bound.
Overflow diagnostics MUST identify response/capture bytes separately from
generated tokens and explain configuration and policy reapproval. No repair
MAY automatically replay tasks, enlarge explicit approved limits, or certify an
independent compliance review. The requested budget repair has a deliberate
advisory exception while review receipts remain unavailable.

Maerg MUST consume shared provider/profile resolution and native runtime
mechanisms without yielding task policy, context, authorization, acquisition,
verification, promotion or evidence authority. Explicit run selections MUST be
resolved once and recorded. External-agent profiles that cannot meet the
protected broker contract MUST fail before effects without host fallback.

Protected attempts MUST emit bounded versioned diagnostic events during
execution, not reconstruct their only trajectory after completion. Required
recording failure MUST prevent later effects. Read-only observers MUST not own
execution. Optional controls MUST be explicitly authorized, record guidance,
preserve approved context/grants and accounting, and never promise rollback or
resume of unknown effects. Diagnostics remain distinct from canonical evidence.
Independent tool-free reviews MUST retain these diagnostics and cancellation,
but MUST explicitly refuse supplemental guidance to preserve clean-slate
source-only and source-blind boundaries.
Shared-registry role `redaction_values` MUST be applied, not silently ignored.
Review diagnostics MUST redact decoded values before JSON encoding and cover
JSON-escaped model report text across streamed chunks.

### REQ-ARTIFACT-MODEL

A new project MUST contain versioned `VISION.md`, `ARCHITECTURE.md`,
`ROOT_CONTRACT.md`, configuration, and a root component with
`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`, and `IMPL.md`.
Every discovered child component MUST use the same adjacent five-artifact set.

### REQ-COMPONENT-DOCUMENTS

Kvist MUST create deterministic requirements, contract, and design templates
without overwriting an existing document. It MUST validate each document's
version marker, required section order, uniqueness, and nonempty content and
return line-aware diagnostics without rewriting user content.

Required-section content MUST include subordinate Markdown headings and their
bodies. Fenced examples MUST NOT declare required sections. A recovery placeholder
MUST be structurally valid but durably block acceptance and task execution until
resolved. Inspection MUST distinguish this condition from malformed documents.
Immediate-parent contract and global project-intent blockers MUST propagate,
without introducing implicit peer context.

### REQ-DISCOVERY-STATUS

Kvist MUST discover the configured recursive component hierarchy
deterministically within configured hard bounds. Status MUST validate all
adjacent artifacts and report missing, invalid, unsupported, stale, blocked, or
current state without modifying project files. Every status report format
MUST explain a non-current project state: each non-valid root artifact with
its exact reason, any project-root diagnostic and discovery error, and a
concrete next action that names the unblocking command (`kvist init` for
uninitialized projects, `kvist repair` when the only defect is an unsorted or
duplicated TODO-queue set list or missing timestamp metadata).

Detailed reports MUST keep their layout aligned: the per-document
`expected`/`observed` revision lines under a changed document MUST carry the
same left border as the surrounding overview lines, aligned under the changed
document's name. A blocked task's `blocked_reason` first line MUST be shown
in full — the queue's own text bound and soft wrapping bound the display,
never a renderer-side truncation with ellipsis. Compact project summaries MAY
show blocker counts and a command for component details instead of full reasons.

### REQ-SCOPED-STATUS

Human-readable `status` MUST default to a compact project overview with exactly
one table row per matching component, including state, artifact health, task
progress and a concrete next action. It MUST NOT repeat per-component artifact
tables, revision digests or full task reasons in this overview. Non-current
global project diagnostics and actionable failures MUST remain visible.
Execution suggestions MUST require both a current project and a current
component, in compact and detailed Markdown alike.

Status MUST distinguish dependency-ready work from a continuous run that
cannot start because of a dirty initial checkpoint scope or an authenticated
retained ledger whose task definitions cannot be adopted. The compact view
MUST identify the blocker and point to component details. Details MUST name
the affected paths or retained ledger and give safe, specific next steps.
An unavailable checkpoint inspection MUST NOT be presented as a clean
baseline. `--unfinished` MUST retain current components with incomplete
tasks as well as non-current components. These observations MUST NOT write
workflow or Git state, change admission rules, or imply permission to run.

An optional component argument MUST restrict every report format to that exact
discovered component, not its siblings or descendants, and human output MUST
show its full details. `--details` MUST expand project scope to the existing
detailed view; with an explicit component it MUST retain that component filter.
Existing artifact/state filters MUST remain effective. Explicit project
selection and the version-one native text/JSON report shapes MUST remain usable.
Invalid or undiscovered component selections MUST fail clearly, never silently
fall back to project output. Inspection MUST remain read-only.

In both interactive hosts, selected-component focus MUST visibly prefill
`status`, including submission without a trailing space. Explicit selection and
manual deletion MUST remain effective. History recall MUST use the same visible
insertion/deletion rules as typing. `cd` MUST never prefill its destination;
bare `cd` MUST clear focus and restore project-level operation/history, while
explicit `cd COMPONENT` changes focus and `cd -` remains a project-level shortcut.
This human-requested bundle has an explicit advisory exception while native
intent-review receipts are unavailable; no acceptance or review receipt is implied.

### REQ-PROJECT-REPAIR

Kvist MUST provide bounded recovery without requiring manual artifact edits.
Default repair MUST plan comprehensive deterministic salvage, first trying
lossless queue normalization, missing timestamp metadata and dependency
declaration ordering. Valid queues
MUST remain exact.
Every rewrite MUST retain a private, durable original and report its location.

Salvage MUST preserve independently valid tasks, explain every
reconciliation and removal, and validate the resulting queue with the ordinary
strict validator. Missing dependencies, cycles, conflicting identities and
missing lifecycle predecessors MUST NOT be repaired by silently weakening
dependencies or manufacturing verification. Ambiguous timestamp reconciliation,
field removal and task removal require approval of the exact proposed changes.
Unsupported schemas MUST NOT be silently migrated.

Absent historical timestamp metadata MUST be repaired automatically with a
backup, without approval, task removal, status/blocker changes, weakened edges,
cleared finalization references or changed component acceptance metadata.
Existing valid dates MUST remain exact. Missing creation/update dates MAY use
explicitly synthetic chronological lower bounds; missing completion MUST remain
null, including for a previously completed task. Such tasks MUST carry durable
machine-readable unknown-history provenance, not fabricated completion evidence.
An otherwise-valid completed task with this provenance and unknown completion
MUST pass native validation. Known dates MUST still satisfy ordinary validation.
Malformed supplied history alone MUST NOT discard a task or its dependency
closure; approval MAY convert it to an explicitly blocked recovery record
retaining identity, authored fields and edges. Synthetic recovery timestamps
MUST NOT imply observed creation, update, completion or verification.
Subsequent explicit transitions MAY resume work but MUST preserve that provenance.
Lossless metadata repair MUST retain ordinary lock and attempt-evidence guards;
unresolved execution evidence MUST NOT become implicitly accepted.

Every root/component artifact MUST have a template-reset fallback, including
malformed syntax, invalid encoding, missing files and wrong filesystem types.
Before reset, Markdown salvage SHOULD preserve prose while repairing
current-format markers/headings and required-section structure. Missing content
MUST be labeled a recovery draft with a durable blocker, not invented stakeholder
intent or evidence. Fences alone MUST NOT force a reset when section boundaries
are unambiguous. Native reset drafts MUST also retain a blocker.
An explicit clean slate MUST offer fresh root/component drafts and archive
project-owned workflow state, preserving source and VCS data. Reset drafts and
salvaged queues MUST NOT constitute acceptance, certification or proof that
prior execution had no effects. Live operations MUST block mutation. Ordinary
repair MUST preserve fenced or unresolved attempt evidence; only an explicitly
approved clean slate may archive it, with an effects-remain-unknown warning.

Destructive recovery MUST first preview affected paths, old/new values or task
removals and reasons, then require a content-bound approval token. Changes to
the inspected inputs invalidate approval. Dry runs and unapproved proposals
MUST NOT modify managed artifacts or create backups. The sole staging exception
is an explicitly requested new AI proposal file; dry runs MUST NOT create it.
Backup failure MUST prevent mutation; partial application
MUST retain originals and a manifest explaining progress. Recovery MUST operate
with alternative private backup storage when the default is obstructed.
Intact quarantine MAY require same-filesystem storage, with an explicit
alternative-directory hint rather than deletion of an unbacked object.
Recovery MUST operate
without valid project configuration, inspect recursively within explicit bounds,
reject traversal and link-like parents, and report discovery/I/O/bounds failures
rather than claiming success. Disk and permission failures remain actionable
environmental blockers, not permission to discard unbacked data. The command
MUST exit nonzero while structural artifact problems or unapplied proposals
remain. Tests MUST cover the reported completion timestamp, ordering, salvage,
approval binding, resets, backups, invalid configuration and filesystem gates.
This human-requested expansion has an explicit per-bundle advisory exception
while review receipts are unavailable; independent observation/comparison remain
separate from implementation.

The shell MUST discover repair options at an empty argument and at `-` or `--`,
without requiring a prefix. A completed `-- ` separator and pending option values
MUST retain their normal positional/value semantics.

An opt-in native local-model fallback MUST attempt bounded, tool-free proposed
replacements when deterministic salvage cannot preserve data. It MUST work
independently of valid project configuration, never infer original timestamps or
certify authored intent, never edit managed files directly, and never require
serving-capacity discovery. Strict native validation MUST gate staged candidates.
The proposal MUST freeze model output and original/context fingerprints; applying
it MUST not invoke the model again. Unknown paths, unsupported schemas, active
execution, malformed output, stale inputs, exceeded bounds and unavailable models
MUST fail explicitly without managed writes. AI-authored Markdown requires a
blocker; AI-recovered queues require stale authority and blocked, unknown-history
tasks. Approval MUST bind the exact frozen proposal as well as ordinary inputs.

### REQ-REVISION-PROVENANCE

Each queue MUST record SHA-256 revisions for local requirements, contract, and
design and, for a non-root component, its immediate parent contract. Status
MUST attribute each mismatch separately. Parent requirements or design changes
MUST NOT propagate merely because they are internal to the parent.

### REQ-TASK-QUEUE

`TODOS.yaml` MUST be a strict, versioned, deterministically serialized local
DAG. Tasks MUST have stable IDs, bounded purpose and outcome fields, durable
requirement references, legal lifecycle states, timestamps, and dependencies.
New delivery chains MUST order implementation with white-box tests,
independent public-contract tests, fresh read-only source-quality review,
specialist security audit, then compliance review. The CLI and TUI MUST select
and display the delivery task by its stable public ID, never by a phase ID.
Each phase keeps its own brief, evidence and durable execution state.
Selecting one task MUST run only its serial phases and stop when it finishes
or cannot advance. Material review findings MUST stop later phases pending
human disposition; remediation is separately planned and reviewed.

### REQ-TASK-LIFECYCLE

Task execution MUST NOT request scheduling confirmation.
Progress MUST NOT overwrite terminal input, retry notices, or streamed output.
Result presentation MUST retain complete diagnostics and actionable commands.

Protected inference requests MUST automatically
retry transient transport failures and HTTP 429/500/502/503/504/507 responses
within the approved wall/token budgets and selected attempt limit. Backoff
MUST grow exponentially with bounded jitter and remain cancellable. Each retry
MUST report its phase, model, attempt, cause and delay on stderr and in the live
journal. Exhaustion MUST identify the stopping bound and selected endpoint.
Transient failures after provisional streamed progress MUST be retried without
executing incomplete proposals; discarded progress MUST be explicitly reported
on stderr and in the journal. Cancellation, invalid input and required-recording
failures MUST NOT be retried. Effects and verification commands MUST
NOT be replayed automatically when their effects may be unknown.

Protected task requests MUST allow 4096 concurrent processes and threads.
Verification MUST distinguish a sandbox process-limit interruption from a
source failure. For native Rust, a known process-limit interruption MUST get
a bounded same-stage retry with reduced parallelism, retaining the command
and evidence. A persistent interruption MUST give the model a focused
opportunity to address task-owned concurrency before it can block the task.
Verification coverage, permissions and existing hard bounds MUST NOT be weakened.

Protected Rust authoring MUST explain that verification already runs inside
Galla and that a native test requiring a new Galla instance belongs in an
explicit host lane. A failed Rust test stage reporting Galla's nesting refusal
MUST get one focused correction opportunity before a repeated refusal can
block with host-lane guidance. That signal MUST NOT establish a result for
an intentional-red regression or grant host execution. Bounded failure
diagnostics MUST retain both the opening context and final assertions when
available. The same scoped advisory exception applies to this increment.

Ordinary execution and verification failures MUST return failure, persist a
blocked task with the underlying cause, and identify the attempt and inspection
and retry commands. Evidence-persistence failures MUST preserve the unresolved
attempt and explicitly report that state instead of hiding the original error.
Attempts started within the same clock second MUST retain distinct logs and
diagnostic journals without overwriting prior evidence.
Selection MUST NOT run new work in a component with an unresolved attempt.
Failures, decisions and pending human finalization leave the affected
task incomplete without claiming completion; continuous scheduling is governed
by REQ-CONTINUOUS-EXECUTION. Existing ambiguous attempts MUST NOT be
retrospectively certified.
This human-requested repair has an explicit advisory exception while receipts
are unavailable; independent review remains separate from acceptance.

An explicit human `task finalize ... block --reason ...` MUST remain available
when otherwise valid, VCS-tracked component intent is stale or another task is
blocked. It MUST bind the latest exact task/attempt, retain prior evidence and
effects, and record rejection without certifying completion, no execution or
rollback. Rejection MUST NOT require unchanged accepted-result digests or
current execution approval. Malformed artifacts, active locks and explicit
recovery fences MUST remain protected. A failed disposition write MUST NOT
silently release unresolved execution; repeating that same block decision
MUST be able to finish its interrupted recording.
Read-only task-log inspection MUST remain available while intent is stale.
After abandonment, acceptance MUST report remaining blocked tasks accurately
and identify acceptance-before-transition recovery order. This human-requested
repair has an explicit advisory exception while review receipts are unavailable.

Task selection MUST require a current, completely VCS-tracked component.
Ordinary transitions MUST require complete tracked artifacts and current intent;
blocked task state alone MUST NOT prevent an otherwise legal human transition.
Writes MUST use exclusive user-owned locking, legal transitions,
atomic queue replacement, and append-only prepared/committed attempt evidence.
Stale locks and ambiguous prepared attempts MUST require explicit recovery.
Recovery MUST bind a unique attempt, pre-state, intended post-state, approved
policy, and write scope; it MUST NOT infer rollback, completion, or absence of
effects from a missing process.

### REQ-TRANSITION-RECOVERY

Every documented task-state edge MUST work through the command boundary,
including entering and resuming awaiting-decision with its required reason.
Rejected ordinary transition requests MUST leave queue and evidence unchanged.
Verification MUST cover all 25 state pairs, reason and dependency gates, stale intent,
terminal states, and supported recovery sequences, not only the pure enum.
Guidance MUST name commands their own state gates permit.

Stale-lock removal and authenticated execution-did-not-start recovery MUST
remain available for otherwise valid tracked stale or blocked components.
Neither operation accepts intent, certifies completion, authorizes replay,
or bypasses live-owner, evidence, approval, scope, identity or digest checks.
Missing, invalid, unsupported or untracked artifacts remain protected.
Execution and result acceptance MUST retain their current-intent gates.
Result finalization MUST bind the latest exact task/attempt and MUST NOT
overwrite a conflicting human disposition or authenticated recovery decision.
Finalizing one task MUST NOT invalidate another unresolved attempt's recovery
pre-state; reconcile that attempt before any unrelated queue decision.
Acceptance MUST persist the queue decision before append-only final evidence;
repeating the same non-committing acceptance MUST finish interrupted recording
without duplicating evidence, mutating completed state or replaying effects.
This human-requested verification and repair has an explicit advisory exception
while review receipts are unavailable; independent observation remains separate.

### REQ-DOGFOOD-FIXTURES

Workflow and recovery test fixtures MUST use compact versioned artifact
templates rather than copying the repository's evolving authority documents
or implementation records. Their complete selected context, including local
artifacts, root contract and any parent contract, MUST remain within 16 KiB.
The fixture's 65,536-token context limit and 1,024-token response reserve MUST
remain unchanged; production context limits and lifecycle assertions MUST NOT
be relaxed to repair fixture failures.

Verification MUST establish fixture creation without repository authority
files and rerun affected tests after final intent, queue and evidence updates.
Repository-layout and real-runner tests MUST retain their actual repository
and enforcement checks. This test-only repair has an explicit advisory
exception while review receipts are unavailable.

### REQ-PROJECT-LAYOUT

Kvist's target repository layout MUST place the root maerg artifacts, Cargo
workspace manifest and lockfile, maerg source, and root integration tests
inside one `maerg/` component directory. `sav` and
`galla` MUST be complete child components. Project vision,
architecture, root contract, decisions, licensing, and project documentation
MUST remain outside the implementation component. The migration MUST NOT retain
aliases for the retired paths.

### REQ-EXECUTION-BOUNDARY

Effectful task execution MUST require a complete explicit sandbox policy and an
independently installed runner outside the selected worktree. Kvist MUST
validate the exact runner, Bubblewrap backend, policy, typed path grants,
network capability, environment, command, toolchain, time, output, process,
file, and scratch bounds before invocation and MUST NOT fall back to
unconstrained host execution.

The unreleased `kvist-sandbox-probe-v1` and
`kvist-sandbox-request-v1` contracts MUST be redefined in place. The accepted
version-one request MUST distinguish authoring, dependency acquisition, and
verification, use an explicit working directory and typed argument vector, and
represent every read-only, read-write, context, dependency-cache, toolchain,
scratch, and isolated-lockfile-workspace mount. Legacy version-one request
semantics MUST be rejected.

Authoring agents MUST NOT receive write access to intent, queues,
implementation records, approval material, canonical evidence, Git metadata,
ambient home state, or child and peer implementations. Verification MAY
receive read-only provider source and workspace metadata required by the build
without adding those paths to authoring context or write authority.

Read access is a separate, bounded, logged capability and is not governed by the
write restrictions above; the exact bounds and exclusions are defined by
`REQ-AGENT-READ-SCOPE`.

### REQ-AGENT-READ-SCOPE

An authoring agent MAY read the whole current project and the source code of
approved dependencies, so it can navigate, understand, and correctly modify the
component it is working on. Reads do not change state; they MUST be bounded by
per-file size, total bytes per turn, and directory recursion depth, and MUST be
recorded in the durable trajectory so the run remains inspectable. Reads MUST
never surface user-owned secrets outside the project: approval material, the
user-owned authentication secret, and ambient home state remain outside the read
scope.

### REQ-COMPONENT-WRITING-SCOPE

An authoring agent MAY write any part of its own component directory, including
component-root files such as `Cargo.toml`, `deny.toml`, and build scripts, but
MUST NEVER write Kvist-controlled intent and record documents
(`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`, `IMPL.md`), the
component's `.kvist` state and evidence, its `.git`, or any sub-component
directory. A sub-component is any directory that is itself a component by the
discovery rules; it is identified and excluded from the writable scope.

`write_file` MAY fully overwrite an existing file, because every authored file is
version controlled and its commit is gated on full human review, so any change
can be reverted. `edit_file` remains available for targeted, identity-bound
replacements. The broker's writable scope is the component directory minus the
exclusions above; everything outside it is refused.

Within a model turn, bounded `edit_file` calls for the same normalized
destination MUST compose in proposal order against one starting revision and
commit as one file replacement. Kvist MUST validate the starting revision and
approved final bytes without hashing or writing intermediate revisions. A
non-unique replacement, a same-file mix of edits and a full overwrite, or a
confirmed starting revision rejection MUST produce no write for that file and
steer the model in the same attempt. An uncertain dispatch MUST NOT be retried
automatically.

The file broker MUST NOT reject Rust source based on a heuristic brace count.
The approved verification command supplies authoritative syntax diagnostics.

### REQ-DEPENDENCY-ACQUISITION

Dependency acquisition MUST be a distinct approved phase. Cargo MUST be able to
resolve and download new or changed dependencies from exact configured
supported sources into explicitly granted persistent native cache data roots,
with a private writable administrative `CARGO_HOME`, isolated writable lockfile
workspace and separate target scratch. No complete user Cargo home, host
configuration or credentials are mounted. Acquisition is exactly non-compiling
`cargo fetch --locked`; changed lock bytes fail rather than become readiness.
Initial source support MUST cover canonical crates.io sparse-index and crate
download origins. Additional registries MUST declare exact index and download
origins. Git dependencies MUST initially require an exact approved repository
URL and immutable revision.

The acquisition phase MUST NOT execute dependency build scripts. Successful
acquisition MUST retain native Cargo verification, exact source policy and
approved write roots, without a per-file promotion inventory. No arbitrary
publication destination may be inferred. Verification MUST run exactly
`cargo test --offline --locked`, with denied network, read-only native source
data and private writable administrative/target scratch.

Current implementation status: the maerg implements typed, bounded planning with distinct host/sandbox paths and isolated lockfile
identities. Galla independently validates exact source/phase/grant topology and
enforces namespaces and transport. Protected model request fulfillment remains
separate and unsupported; explicit operator cache preparation is not fulfillment.

### REQ-DEPENDENCY-REQUEST

An agent MAY request a new or changed dependency mid-task, because the required
dependency is often only known while implementing. A request carries the crate
identity and an exact, approved source. When the request matches the configured
supported package sources and all bounds, the maerg MUST fetch it in the distinct
dependency-acquisition phase, bind the lockfile before/after identities, promote
an immutable generation, and allow the agent to continue using it, all without
human intervention. The request and its outcome MUST be recorded durably as
evidence.

When a request needs a source, registry, or git revision outside the approved
policy, it MUST NOT be applied automatically. It is instead surfaced to the human
as a blocking decision and placed the component in an awaiting-decision state
until the human approves it, rejects it, or narrows the policy.

Current delivery limitation, exposed by the independent ADR 0015 source review:
the broker evaluates requests, but exact request-to-lock identity binding and
automatic fulfillment is unavailable. The former automatic host-provisioning
fallback is not an implementation of the protected requirement above. Protected
requests now fail explicitly before provisioning effects, even if unrelated
vendoring is ready. Explicit human `kvist vendor` remains separate. Automatic
fulfillment is an unmet target requiring arbitration, not an approved deferral
or a claim of compliance. Out-of-policy requests still surface a decision.

### REQ-RUST-TOOLCHAIN

The Rust toolchain used by offline Cargo verification MUST be a pinned,
host-provisioned artifact with durable, versioned state. When a project root
contains `rust-toolchain.toml` (preferred) or `rust-toolchain`, its channel
MUST be the authoritative toolchain selection; otherwise the rustup default
MUST be used and recorded as such. Channel parsing MUST fail closed on
malformed, oversized, or link-like pin files, and channel syntax MUST be
validated to the rustup-supported forms (exact versions, `stable`, `beta`,
`nightly`, and dated variants).

Toolchain provisioning MUST be a distinct host-authorized step performed
outside the sandbox (ADR-0012): it resolves the pinned channel, installs it
via `rustup` when absent (the supported upgrade and downgrade path), validates
the resolved toolchain layout, and records a versioned manifest under
`.kvist/` carrying the channel, toolchain root, exact cargo path, and cargo
content digest. Builds and verification MUST NEVER install, upgrade, or modify
a toolchain; they MUST only consume an already-provisioned one. Verification
MUST resolve the toolchain channel-explicitly (independent of the process
working directory and ambient rustup overrides) and MUST fail closed with an
actionable message when the pinned toolchain is absent or the recorded manifest
no longer matches the on-disk toolchain.

Runtime shim directories used by dependency acquisition and offline verification
MUST be private, per-operation, outside the project, and retained until the
runner returns. They MUST be removed when their owner is released, including
on failure, without replacing another operation's shims or leaving escaping
symlinks in the writable checkout. Scope validation MUST NOT exempt `.kvist`.
This user-requested repair has an explicit advisory exception while review
receipts are unavailable; it does not accept intent or certify compliance.

Current implementation status: implemented. Pin parsing, channel validation,
the host provisioning step (`kvist toolchain`), the durable manifest,
and channel-explicit, fail-closed enforcement on use are implemented and
evidenced by unit tests plus end-to-end tests, including a pinned
`nightly` toolchain built and tested offline in the sandbox. The authoring
path also consumes installed-only resources as described below.

### REQ-LANGUAGE-SUPPORT

Sandbox language tooling MUST use bin-only search paths, including
`/usr/local/bin`, and exclude the standard administrative directories before
and after canonicalization when locating host tools. All authoring and
verification requests consume Galla's live read-only standard System view,
including sbin; no additional host write or capability authority is granted.

Language support in the build flow MUST be declared, evidenced, and bounded
per language. A language is supported for a phase only when an end-to-end
integration test vendors (or otherwise provisions) a small real project on the
host and runs its real build/test offline inside the Bubblewrap sandbox,
asserting a successful run; legacy language tests MAY self-skip on hosts without
the live sandbox. Supported languages and their limitations MUST be documented in the
component README and this component's contract.

Rust uses native read-only Cargo sources and pinned installed toolchains.
Go uses the native read-only module cache. Python and JavaScript retain useful
installed environments/project-native caches; C/C++ uses the native Conan home
or installed vcpkg root. These strategies are wired into explicit `kvist vendor`
and the shared network-denied verification topology. Evidence MUST distinguish
cheap catalogue/presence checks from executed offline builds and source-integrity
attestation. JVM and Ruby remain zero-dependency/system-only. Container-based builds, toolchains without an offline/locked mode,
toolchains requiring ambient home/global mutable state, and GPU/accelerator
toolchains MUST be documented as explicitly unsupported.

Current implementation status: the generic test-command path and the Rust
closed topology are implemented and evidenced (Rust by
`offline_cargo_verification_e2e`). `kvist vendor` dispatches per detected
language strategy, and every vendored non-Rust project verifies through the
shared offline language topology (ADR-0013): vendoring enforced, vendored
material mounted read-only with the lock-file digest identity, one writable
scratch at the fixed Cargo scratch destination, network denied, and the
language's canonical offline test command (or, for C/C++ only, the approved
`[test_policy]` command). Go, JavaScript, Python, and C/C++ are vendored-supported and evidenced end to
end by `language_offline_e2e` (`go_offline_verification_builds_and_tests_denied_network`, `javascript_offline_verification_builds_and_tests_denied_network`, `javascript_pnpm_offline_verification_builds_and_tests_denied_network`, `python_offline_verification_builds_and_tests_denied_network`, `c_offline_verification_builds_and_tests_denied_network`, `c_vcpkg_offline_verification_builds_and_tests_denied_network`, `python_uv_lock_offline_verification_builds_and_tests_denied_network`). JavaScript is vendored-supported for npm (`package-lock.json`), yarn (`yarn.lock`), and pnpm (`pnpm-lock.yaml`); the pnpm path vendors the content-addressable store. Both `requirements.lock.txt` (pip) and `uv.lock` (uv) locked Python projects vendoring and verify offline; a `uv.lock` project is provisioned by exporting its exact resolved graph with `uv export --locked` before the locked wheels are vendored and installed into the venv. C/C++ is vendored-supported for Conan (`conanfile`) and for vcpkg (`vcpkg.json`); the vcpkg path vendors the whole vendored vcpkg root. The
Rust authoring MUST expose the complete validated standard-layout installed
Rust inventory and its targets read-only through System/Toolchain grants.
For Rust projects, it MUST initialize sandbox-private selection settings from
generated templates, preserve the project pin or otherwise host default and
support invocation-local `rustup default` without host mutation, installation
or network access. PATH tools MUST agree on selection and Cargo MUST default
to offline/locked vendored resolution. Non-Rust authoring MUST retain its
approved environment and MUST NOT require Rust. Protected component artifacts
and peers MUST NOT gain write authority. Staged resources MUST remain owned
through execution and be included before mount-plan hashing.
An ordinary, non-ignored native test MUST verify installed inventory/default
parity, selection, offline builds and host non-mutation; missing prerequisites
MUST fail explicitly, not skip or install anything.
The requested repair has a per-bundle advisory exception while receipts are
unimplemented; independent observation and comparison are not acceptance.

For Rust authoring, declared workspace members and local path dependencies
inside the approved project MUST be available as read-only build resources,
with original workspace metadata and lockfiles at a consistent sandbox-native
topology. This is explicit human-approved build context, not implicit peer
prompt context. Provider intent/state, user homes and operational caches MUST
remain excluded. No peer write authority may be added. Out-of-project,
linked, unsupported or over-bound declarations MUST fail explicitly.
PATH Cargo MUST build through this view; formatting/compiler source paths for
the authored component MUST resolve back to its existing writable scope.
Non-ignored tests MUST build a real multi-crate workspace with inherited
package/dependency fields, verify immutable provider source/metadata and
unchanged host locks, and cover invalid dependency paths.

### REQ-READ-ARGUMENT-RECOVERY

Protected authoring MUST provide read-only literal search of component files.
Traversal, bytes, results and elapsed work MUST be bounded without pre-counting
the tree. Incomplete searches MUST identify the limit and suggest narrowing.

Malformed arguments to known protected read tools MUST receive a precise failed
tool result and a bounded correction opportunity within the same attempt and
approved limits. Do not execute effects or surface decisions from that batch,
guess a target, broaden read scope, or replay earlier work. Actual denials
remain fail-closed. If corrections are exhausted with effects accounted for,
durably block only the affected task and continue independent work under
REQ-CONTINUOUS-EXECUTION. This human-directed increment uses the same scoped
advisory exception; independent review and acceptance remain separate.

### REQ-AUTHORING-OUTCOMES

Protected authoring MUST reject tool batches that cannot fit in a follow-up
request without dispatching them. Feedback MUST distinguish narrowing a
proposal from reissuing it after a bounded fresh-context handoff. Fit paged
observations within the model's available budget without truncating durable
evidence or expanding approved limits. A shortened numbered file page MUST
identify the actual delivered range and its continuation, not the range in the
durable record. A reconciled task that still cannot
fit MUST be deferred, not completed or treated as a human decision.

The agent MUST be offered a structured `report_result` with a summary and
specific file evidence changed by a confirmed authoring effect in the
current run. Initial test and implementation attempts that declare named
regressions MUST NOT reach verification on prose alone without a confirmed
net file change; give focused feedback before blocking. Reading a file, writing identical bytes, or reverting
every edit is not evidence of work. Refocus in a fresh conversation MUST retain
bounded file locators without copying prior tool results or replaying effects.
Repeated no-progress refocus MUST terminate with a task-local blocker instead
of restarting indefinitely. The blocker MUST report observed progress, not
infer a missing prerequisite. Protected authoring MUST offer a structured
`request_information` escape hatch for a specific missing prerequisite.
It MUST preserve prior effects, execute no sibling calls, retain a redacted
request, and block only the affected task when effects are reconciled. It
MUST NOT authorize new reads, dependency acquisition, or a decision. A task's
declared required read paths MUST be checked through the broker before model
inference; unavailable inputs MUST produce actionable task-local blockers.
An unrecognized absolute read path MUST get bounded path correction without
consuming the allowance for unauthorized tool proposals. Independent
audits and reviews MUST leave a timestamped, attempt-bound
report persisted by the host, without acquiring authoring authority. Invalid
submissions receive correction feedback. A report asks the host to verify;
it never authorizes effects, claims acceptance, or overrides verification.
Decision proposals retain the concrete choice, intent reference, alternatives
and consequences required by the decision contract. This increment uses the
scoped advisory exception; independent review and acceptance remain separate.

### REQ-CONTINUOUS-EXECUTION

Bare `task run COMPONENT` MUST execute dependency-ready tasks iteratively,
without confirmation or a task-count ceiling, until ready work is exhausted
or execution cannot safely proceed. An explicit task ID
MUST execute only that task and retain prerequisite checks. `all`, item-prefix
execution and `run-all` MUST NOT be alternate batch interfaces.
With no component argument, `task run` MUST select components with current
intent and dependency-ready tasks across the project in stable path order.
Task-level blockers MUST NOT disqualify an otherwise eligible component.
Each selected component MUST use the same supervised continuous execution and checkpoint
rules. A task awaiting a decision MUST NOT run or satisfy a dependency, but
MUST NOT stop independent ready tasks in the same or later components.
An active item waiting on a decision MUST NOT strand independent ready tasks
just because that item also contains a separate, previously paused task.
Continuous execution MUST report how many tasks are awaiting decisions in
its selected scope, including decisions already queued before the run.
Count tasks awaiting decisions, not their dependents or other blockers.
Project-wide results MUST identify the components with queued decisions so
operators can review them together later.
Continue by default after a durably reconciled task outcome. Stop only when
cancellation or an explicit safety fence prevents continuation, including
uncertain effects, missing evidence, or invalid shared execution/checkpoint
state. Do not retry a deferred task in the same scheduling pass. Exhausted
temporary model availability failures MUST defer a reconciled task rather
than block it. Recoverable invalid output and proposals MUST get focused
feedback before repeated failure can block that task alone.
A task whose ordinary verification failure is fully observed or whose
tool-free review generation stalls MUST NOT stop independent ready work once
the failed attempt is durably blocked and reconciled. Do not replay the task
or publish its unfinished item while continuing. This also applies when
ordinary verification still fails after the bounded repair rounds or recurs
without source/test progress. Neither case constitutes a human decision.
A clean authoring run that explicitly reports a current task blocker MUST
receive the same isolated disposition once its evidence is durable. Ordinary
report prose MUST NOT be interpreted as a blocker.
An authoring generation that ends at the provider's output-token limit MUST
exclude the incomplete turn from the conversation and tool dispatch and try
a focused correction within the existing approved allowances. If correction
for truncation or repetitive generation is exhausted and all effects and
evidence are accounted for, only that task and its dependents MUST remain
blocked.
The recognized llama-server grammar-stack failure MUST receive at most one
focused fresh-context correction per authoring and repair sequence, within the
remaining approved allowances. No partial tool intent may execute. If it cannot
recover, independent work MUST continue after durable clean reconciliation.
Failure briefs MUST separate operational recovery from human decision actions.
Failure summaries MUST prioritize the latest stopping cause and retain the
relevant end of verification output, including assertions after passing tests.
A stalled review generation
MUST receive one fresh, targeted correction per review within the original
attempt, model-attempt, wall, and token limits. The correction MUST retain
the same phase and evidence. A discarded generation MUST NOT create a
decision or count as a successful review. Cancellation and shared execution
or checkpoint failures still stop execution.
A project-wide run MUST report a retained ledger's definition mismatch and
skip that component, without bypassing the ledger or starving its peers.
It MUST also report and skip component-local admission failures, such as a
held operation lock, an unresolved attempt, or dirty paths in a new checkpoint
scope, without clearing the fence or stopping independent components. An
explicitly targeted component MUST retain its nonzero error for admission
failures.
If no component has ready work, report that outcome without starting a task.
Deleting an editable component prefill MUST restore project scope, not
implicitly target the focus or cwd.
Successful execution MUST be distinct from human acceptance; default runs MUST
not invoke human acceptance automatically. Completed component execution MUST
durably await final human approval.
Explicitly scheduling new work after that terminal execution state MUST permit
a fresh approved run/baseline without replaying or accepting previous work.

An explicit `item` identity groups serial phase records as one selectable task.
Implementation includes passing white-box tests. A separate contract-test task
MUST depend on implementation and MUST use the component's public boundary.
Contract-test authoring MUST be limited to a per-component directory outside
the component, approved intent and public interface information; it MUST NOT
read or change implementation files, change component-local tests, or
observe or edit another component's suite, including a descendant's. The
approved verifier MUST run the component's tests and attributed external
contract cases. Every task must have passing approved verification before
completion. A failed contract assertion MUST block the item and require a
separate development follow-up; the contract-test author MUST NOT repair the
component or weaken its assertions to pass.
Completed historical tasks MUST NOT block new work merely because their names
predate that convention. Items MAY be implementation-only, review-only or a full
lifecycle; component-wide lifecycle ordering and implementation verification
still apply, and final review remains separate from checkpoint commits.
All active tasks sharing that prefix belong to the item; unrecognized IDs MUST fail
explicitly before automatic item commits rather than guess ownership. Item
checkpoints MUST wait for all defined item tasks, including every test,
implementation and review task belonging to that item. Valid dependency order
MUST take precedence over contiguous item layout. Configurable local commit
frequency MUST default to per-item, permit
per-task, per-component or manual commits, and be approval-bound. Per-task
mode MUST checkpoint each successfully completed task before selecting the
next. When continuing past an unfinished checkpoint group
would mix its changes with later work, the executor MUST defer those automatic
checkpoints until the component completes, without publishing unfinished work.
The TUI MUST expose the current setting and allow an idle operator to
change it without granting execution approval. Checkpoint commits
MUST NOT imply acceptance, include unrelated changes, push, amend, or bypass
signing policy. Dirty overlapping paths, concurrent changes and failed commits
MUST stop clearly; retained pending commits MUST be resumable without rerunning
successful tasks. Crash recovery MUST NOT infer that unknown effects are safe.
Checkpoint Git/signing commands MUST have bounded capture and deadlines and
honor cancellation, rather than hanging unattended runs on an interactive or
stalled helper. A stopped checkpoint MUST retain recoverable known state.

Security task observations MUST use a fresh source-only context. Compliance task work
MUST derive source-only observations in one fresh request and compare them
against intent in a separate source-blind request, without authoring tools.
Host-written observations/reports MUST be durable; decisions MUST pause dependent work,
and report existence MUST NOT itself be treated as acceptance.
Each independent review MUST start with a bounded, selected-task evidence
map, not whole files, bulk source or raw verification logs. The source-only
observer MUST NOT receive the task definition or intent; its evidence map
may be selected for the task by the host. A source-blind comparison starts
with excerpts of the selected task's uniquely resolved intent locators.
Reviewers MAY request bounded excerpts from the same phase's approved inputs;
limits MUST be independent of serving context size and share the task wall
and token budgets. Missing or omitted evidence MUST be reported as a limit,
not inferred to be a pass, defect or human decision.
Cancelling a tool-free review before its final report MUST stop scheduling
and return the task to pending after durable reconciliation, retaining any
already recorded observation. This MUST NOT relax recovery for interrupted
authoring or failed evidence writes.
Final review reports MUST NOT fail solely for exceeding a writing target.
Keep an independent UTF-8 byte limit for retained evidence. Report true
output violations with their phase, cause and applicable bound, and isolate
a rejected report after durable reconciliation rather than stopping unrelated
ready work. Do not truncate a report into acceptable evidence.
When independent work remains ready, Markdown status MUST distinguish ordinary
blocked tasks from a component-wide execution fence and point to continuous
scheduling.

The requested workflow change has an explicit advisory exception while review
receipts are unavailable. Independent post-code observation/comparison remain
required.

### REQ-TASK-RUN-FEEDBACK-AND-QUALITY

The TUI MUST distinguish command focus from the component actually executing
and keep the active task ID, its one-based declared queue position, and
component completion count and percentage visible outside the scrolling
transcript. Completed tasks, not just ready tasks, determine progress.
Interactive task runs MUST enforce the same supervised completion and
checkpoint rules as non-interactive runs.

Rust test and implementation tasks MUST pass a formatter check, strict
linter, build, and test in that order before recording completion or offering
implementation finalization. Missing tooling or any failed stage MUST prevent
completion, checkpointing, and dependent work. Checks are component-scoped
where Cargo permits, with declared dependencies available read-only and no
host or network fallback. Source-blind and source-only review tasks do not
author source and are not separate build stages.

This requested increment uses an explicit advisory exception while review
receipts are unavailable. It does not record acceptance or compliance.

### REQ-SUPERVISED-EXECUTION

The initial production-runner tier MUST be supervised. It MUST require an
unique reviewable attempt and preserve bounded transport retries without
automatically replaying effects. Continuous execution completion MUST remain
distinct from final human acceptance. Explicit single-task execution retains
its separate finalization surface. Timeout,
output breach, runner failure, and ambiguous interruption MUST fence or block
the attempt with bounded evidence.

Unattended _work_ — a task run proceeding across many turns without per-turn
human intervention — is the intended operating mode and does not require the
private bounded workspaces above; final implementation acceptance remains
human-gated, while policy-controlled unaccepted checkpoints follow
REQ-CONTINUOUS-EXECUTION. A mid-run decision that warrants human input does not complete the
task: it places the component in an awaiting-decision state for further
implementation until resolved, as defined by `REQ-DECISION-SURFACING`.

### REQ-MULTI-TURN-EXECUTION

#### REQ-AGENT-RESILIENCE

Protected authoring MUST use Sav's bounded shared streamed-repetition and
progress mechanisms without importing workspace tool authority. Repeated tool
activity alone MUST NOT end or pause an attempt. The host MUST steer the model
toward a concrete alternative in the same attempt, preserve completed results,
and keep suppressing duplicate effects without renewing approved limits. A
genuine human decision MUST explain what choice is needed and why. Loop
handling MUST NOT synthesize completion or report authoring success.
Legitimate novel read-only investigation MUST NOT have a fixed turn ceiling.
Read coverage MUST bind the observed content revision; changed content must
reach the model rather than be suppressed as unchanged. Error observations
MUST retain failure semantics and MUST NOT count as useful reads.
Explicitly signalled incomplete/blocker final reports MUST NOT count as authoring
completion. Genuine alternatives in any proposal field MUST preserve the
decision pause before same-turn effects. Quoted prior errors are not themselves
declarations that current work is blocked.

Verification repair MUST preserve original and repair causes, effect
uncertainty, cancellation and surfaced decisions. All authoring and repair
rounds MUST share any explicitly approved aggregate model wall/token budget
and retain recurring-failure/progress history. Digest/evidence failures MUST
be explicit.
Repair rounds remain finite and cannot advance work without observed progress
or an explicit complete response and clean verification.
Tests MUST exercise false completion, changed reads, novel investigations,
steering past repeated tool batches to a result, a genuine decision or an
approved resource limit, streamed loops, repair failures/decisions, and aggregate
bounds. This user-directed tool recovery repair uses the scoped advisory
exception while review receipts remain unavailable.
Advisory intent review and scoped independent evidence do not mint receipts
or record human implementation acceptance.

A supervised task run MAY execute the agent across multiple model turns on the
host until the agent reports completion, a decision requires human input, a
fatal failure occurs, or an explicitly configured resource budget is exhausted.
The user's intent is at the task level or higher: scheduling MUST NOT depend on the number of
intermediate turns, and normal work MUST proceed without per-turn human
intervention.

Omitting a role's task timeout MUST NOT impose a terminal wall-clock budget.
Prolonged lack of material progress MUST prompt an actionable next step in the
same attempt. Persistent recurrence despite guidance MUST change the model's
working context while retaining the task, observed state, operator guidance and
accounting. Read-only work MUST NOT be pressured into fabricating edits.
In-memory run evidence MUST remain bounded independently of turn count.
Explicit role timeouts remain hard; where configured, they cover the whole
authoring and repair sequence. Each transport attempt and brokered effect MUST
have an independent deadline, clipped by any remaining approved task time.
Directory traversal MUST bound work before sorting; an over-broad scan MUST
return an actionable failure so the model can narrow it without restarting.
Interrupted mutations with uncertain completion MUST stop for explicit
reconciliation and MUST NOT be replayed automatically.
Only transient gateway availability failures are retried a
bounded number of times; response-level failures and surfaced decisions end the
loop deterministically.

Each turn returns untrusted intents that the maerg classifies into exactly one
of: read (bounded, state-changing, logged), write (brokered and applied in the
effect sandbox), dependency acquisition request (evaluated against policy), or
decision proposal (surfaced to the human). Read and write results are fed back
into the model's continuing context; only decisions and fatal failures stop the
loop. Completion is the agent's explicit completion signal together with a clean
verification result; a single turn's success is not completion.

### REQ-ACCEPTED-VCS-COMMIT

Every human acceptance operation MUST produce a canonical acceptance set
binding exact accepted paths, creations and deletions, pre- and post-digests,
queue and evidence changes, review or attempt identity, expected VCS head, and
a bounded commit message. Component, project, and supervised-task acceptance
MUST offer an explicit option to create a local commit containing exactly that
set. Commit automation MUST NOT implicitly stage all files, push, stash, reset,
clean, amend, or include unrelated user changes.

The Git backend MUST preserve unrelated entries in the user's real index and
synchronize only accepted paths with the published commit. It MUST permit
unrelated dirty state, refuse staged overlap with the acceptance set, reject
concurrent head or accepted-path changes, construct the commit through an isolated index,
verify the exact resulting tree, and compare-and-swap the intended branch.
Repository hooks MUST be disabled by default and may run only through a later
explicit approved execution policy. Required signing MUST fail rather than
silently creating an unsigned commit.

Acceptance MUST remain durable if commit creation fails. Kvist MUST retain a
versioned recovery journal and allow the exact pending set to be committed
later without repeating acceptance. One commit per acceptance MUST be the
default. Jujutsu and other write-capable VCS backends MUST fail as unsupported
until independently implemented and promoted.

### REQ-AGENT-INTEGRATION

Kvist MAY invoke configured external agents for explicit prompt or task
operations. It MUST resolve commands without a shell, treat outputs as
untrusted and bounded, retain Kvist role and policy authority, and distinguish
acknowledged host execution from sandboxed task execution. Explicit prompts
MUST allow a configured model to be selected within the chosen role and MAY
apply a typed reasoning effort only when the selected model command declares
support. Plain output MUST contain provider content without a synthetic
completion message; JSON output MUST be one valid object with a `content`
field. Captured bytes that are not valid UTF-8 MUST be represented with U+FFFD
replacement characters.

Role-based prompts, protected tasks, and independent reviews MUST use the
selected role's persisted reasoning effort. Without an override, they MUST
inherit the selected profile's configured effort, otherwise default to `xhigh`
unless the profile declares thinking unsupported. The workspace model picker
MUST let the operator select the role's model and effort before persisting either.

Interactive agent setup MUST automatically qualify a newly generated provider
command with the fixed minimal prompt `Reply with exactly: OK`. Invoking setup
MUST first present bounded provider-advertised model choices when the selected
runtime provider exposes them, with manual model entry available only through
an explicit final custom choice. Invoking setup MUST count as acknowledgement
for those bounded discovery commands and the qualification command only and MUST NOT
authorize later host prompt execution. Failed qualification MUST prevent
configuration persistence unless the user supplied `--force`; that override
MAY persist the failed profile only after displaying an explicit warning and
MUST NOT override cancellation.
In JSON mode, setup prompts and status MUST be written to standard error,
qualification output MUST NOT be forwarded, and standard output MUST contain
exactly one valid result object.

An explicit interactive agent check MUST live-verify each model profile
configured in the selected scope by executing that profile's exact configured
command on the host with the fixed minimal prompt `Reply with exactly: OK`.
The check MUST NOT execute any test command without an explicit interactive
acknowledgement, and that acknowledgement MUST itself be a cancellation
point. For each failing profile, the check MUST offer profile removal (using
the standard profile removal semantics) or temporary ignore (which leaves the
configuration unchanged), and it MUST remain cancellable at every prompt.
`agent role list` MUST present only the predefined roles and their assigned
model profiles and MUST NOT present model profile names as roles.

Initial sandboxed task authoring MAY use local agents without model-network or
credential grants. Future remote model operation MUST keep model transport and
credential references in a host-owned broker outside the effect sandbox and
MUST submit only typed authorized tool requests to the runner.

### REQ-INTERACTIVE-SHELL

The `shell` command MUST provide an interactive workspace shell on an
interactive terminal and MUST fail with an actionable diagnostic when standard
input is not a terminal. It MUST parse lines against the same command surface
as the CLI and MUST derive static completion from that surface so completions
cannot drift from parseable commands. Dynamic completion MUST cover component
paths, task IDs, attempt IDs, model profile names, and the active VCS branch,
MUST refresh after every executed command, and MUST degrade per source without
aborting the session. `task run` without a task ID MUST start continuous
component execution without another confirmation, including headless use.
No-ready work MUST distinguish completed execution from blocked dependencies.

The shell MUST persist an append-only JSONL session journal of final command
inputs and result summaries at `.kvist/session.log` and a line-based editor
history at `.kvist/history`; both are local uninspected state and MUST NOT be
treated as compliance evidence. Command failures, prompt-editor cancellations,
and transient terminal read failures MUST NOT terminate the session; repeated
terminal read failures MUST exit with an actionable diagnostic. SIGINT during
a running command MUST request cancellation, terminate the supervised process
group, and return to the prompt without silently discarding durable task
state. Streaming task execution MUST relay sandbox output to the terminal
while it is produced and MUST retain the full bounded log as evidence. The
status presentation MUST distinguish live task locks from stale ones and MUST
NOT present stale locks as active. Destructive operations MUST require an
explicit in-shell confirmation before executing. Shell presentation MUST
degrade to plain text when `NO_COLOR` is set (any value), `CLICOLOR=0`,
`TERM=dumb`, or standard output is not a terminal, and `CLICOLOR_FORCE` (any
value but `0`) MUST force styling even when standard output is not a
terminal. Styled output MUST keep table columns aligned on visible width,
and titled boxes MUST fit the probed terminal width without truncating
content.

### REQ-MARKDOWN-OUTPUT

Every Kvist command MUST report its result as a well-formed Markdown document
that is the canonical description of that result. The document MUST state the
observed state, document validity, task progress, the next ready task, and an
actionable next step for every non-current state, and MUST render blocked and
awaiting-decision reasons and stale-document revision details as structured
Markdown (headings, tables, lists, fenced code) rather than unstyled text. The
Markdown document is the single source of truth for what a command reports. The
stable `status --format text` and `--format json` report forms MUST be unchanged
so non-interactive consumers and scripts are unaffected, and the plain-text
degradation contract of `REQ-INTERACTIVE-SHELL` MUST still apply when the
terminal cannot host the TUI or styling is disabled. The Markdown is the
presentation of state, not a substitute for the durable artifacts or for
executable tests.

### REQ-INTERACTIVE-TUI

Bare `kvist` MUST open the workspace on capable interactive stdin/stdout.
Redirected invocation MUST remain finite; `--json` MUST never enter a TUI.
The explicit `shell` entry remains available for a project-directory argument
and for the line-oriented degradation path. This human-requested transition
has an explicit advisory exception while review receipts are unavailable.

The terminal host MUST exclusively own drawing and keyboard input. Child
commands MUST use argument-vector dispatch, isolated stdout/stderr and the
existing cancellation/authority boundaries. Live output, errors, tool results
and JSON `report` strings MUST become readable Markdown, not opaque escaped
JSON. Structured report metadata MUST remain inspectable. Terminal controls
from children MUST NOT execute in the host terminal. Execution MUST remain
responsive to transcript navigation and cancellation; quitting MUST reap the
owned command. Pasted multiline input MUST NOT execute multiple commands
without individual submission.

The interactive shell MUST be a full-screen terminal UI in the shape of the
`skott` layout: a status heading, a scrollable main transcript area, and a
command footer. The status heading MUST show the active component together with
its state and task progress, plus the VCS branch, sandbox backend, default
model, and live/stale lock counts. When no component is selected the heading
MUST show the whole project and the shell MUST operate on the project; when a
component is selected it MUST be inserted visibly into the editable command buffer as soon as the next
argument expects a component, except `cd`, whose destination is never prefilled.
Bare `cd` returns to project scope. This is actual prefill, not an omitted-argument
fallback or a completion suggestion. Manual deletion MUST remain effective
and permit another component; ordinary task arguments MUST retain their order. The command footer MUST expose the same command surface as the CLI
with full tab-completion (static from the clap surface, dynamic from the
project state) and MUST provide keyboard-shortcut help rendered the same way
`skott` does it. The TUI MUST degrade to the plain-text line-oriented shell
when the terminal cannot host it.

### REQ-TRANSCRIPT-PERSISTENCE

Persistence MUST retain canonical Markdown, not terminal escape sequences.
Memory and individual file reads MUST be bounded independently of total
history size. Older segments MUST remain reachable without loading the entire
history. Private history MUST reject symlinks/nonregular files, report
recording failures, and never masquerade as canonical task evidence.

The main transcript area MUST be a bounded on-screen window over a durable,
per-component, disk-persisted record of every interaction with Kvist (commands
and their rendered Markdown output). The record MUST be unlimited in size and
MUST split into successive files when one grows too large. The operator MUST be
able to scroll back through the session with a scrollbar. Switching component
MUST clear the transcript area and MUST restore that component's former
transcript when the operator returns to it. The transcript is local uninspected
state and MUST NOT be treated as compliance evidence.

### REQ-SETTINGS-MENU

The workspace MUST offer Kvist-only and Skott-only views in its menu at all
times. Retain the split view until the Sovra cutover defined by
`REQ-SOVRA-WORKSPACE`. Switching MUST NOT cancel work, discard either input
draft, or change execution authority. The independent Skott pane MUST use
the standalone prompt editor, transcript rendering and model statistics,
and MUST accept sandboxed work when Kvist is not running a task, including
steering an active free-form turn. A supervised native task MUST display
live model/tool output, model metrics and the requested effort in Skott.
Protected tool proposals MUST show the tool and useful bounded, redacted
details (such as the path, destination, or read range), including refused
proposals. Do not display write payloads or raw argument objects.
If the effort has not been observed, the display MUST say it is unknown.
Steering MUST go through
the supervised guidance control, never command stdin or a parallel agent.
Independent reviews MUST continue to reject guidance. Kvist MUST show an
in-place turn status and append one final statistics line per native task.

The interactive shell MUST provide a settings menu (the `skott` overlay
pattern) that exposes the major choices: model, reasoning effort, session
history, component selection, theme, and other settings. Selecting a component
from the menu MUST be the same focus change as the `cd` builtin and MUST
pre-fill the component for subsequent commands. Theme, model, and effort
selections MUST persist the preference and apply immediately to the session.

The workspace MUST use one hierarchical menu, available with F2 in either
pane, with Components, Role assignments, Models, Appearance, View, History,
Help and Quit, and Cancel command while work is active. In Kvist, Esc MUST
first dismiss completion, otherwise return one menu level, and open the menu
from the unobstructed workspace. Back-navigation
MUST restore the parent's cursor/filter without changing settings or the command
draft. Quit and Ctrl+Q MUST share cancellation/reaping and warn before terminating
active work. Ctrl+C remains cancel/clear, not quit; CLI editing/completion,
F1 help and transcript navigation MUST retain their existing semantics.

Pickers MUST preselect and independently mark the current choice. Component
selection MUST be searchable and expose bounded recent/pinned shortcuts rather
than an unbounded tab strip. Role settings MUST show developer, architect and
security-reviewer assignments, effective model/effort and their configuration
source. Editing a role MUST NOT change task-kind role selection or approve
policy. Effort inheritance MUST be distinct from explicit `none`; unknown or
unsupported capabilities MUST NOT be presented as verified support. Active
execution configuration MUST remain pinned and settings mutations MUST wait
until the owned command finishes.

### REQ-RUN-RECOVERY

Operators MUST be able to diagnose and reconcile retained continuous-run state
without editing or deleting its ledger. Recovery MUST distinguish a held lock,
an exact prepared checkpoint, a clean scope with obsolete run state, and
uncertain effects. It MUST present an actionable next step for each refusal.
An exact, explicitly approved recovery MUST preserve task state and attempt
evidence, start no tasks, and never infer completion or replay effects.
Status MUST direct operators to run recovery when retained state prevents
ordinary continuous execution.
Project-wide status MUST distinguish dependency readiness from known local
execution fences and name the affected component and next action.
Operators MUST be able to archive exact unmatched journals of removed tasks
with explicit approval, preserving their bytes without inferring an outcome,
changing task state, or assuming that outstanding effects did not occur.
Operators MUST be able to approve preserving a stale run's current files, close
its authenticated ledger when no checkpoint is prepared, and continue without
automatic checkpoints in the replacement run. Retained files MUST NOT be
accepted or staged by this operation.
Keep-work MUST NOT impose a separate changed-path count limit. Its preview
MUST page the complete, approval-bound inventory and allow an invocation
to select a larger page without changing what is approved.
Before resuming inference, the executor MUST validate the retained checkpoint
baseline. It MAY reconcile an advanced Git tip without replay only if the
old snapshot matches its anchor, overlapping staging is absent, recorded
effects still match, and each committed in-scope change agrees with the
current file. A known pre-publication conflict MUST be durable and visible
even when all tasks completed. It MUST stop only the affected component;
uncertain effects and publication failures MUST remain fenced.
Operators MUST be able to reset a selected failed or unresolved task by task
ID without finding an attempt ID themselves. The exact preview MUST preserve
committed work, local file contents, and journal evidence while returning only
the selected task to pending. It MUST NOT assert that unknown effects never
ran or override live locks, pending transactions, or an explicit recovery fence.
Bulk retry MUST offer one exact approval for all unfinished tasks in a
component, listing both affected tasks (including tasks awaiting decisions)
and unchanged pending tasks. Completed tasks MUST remain unchanged. Any
unsafe selected task MUST prevent initial application for the entire batch.
Interrupted applications MUST fence other component writers until the same
approved plan can safely finish, without replaying tasks or duplicating evidence.
Preview, applied recovery and no retained run MUST be distinguishable.
The workspace MUST offer confirmation of the displayed recovery without
requiring the operator to copy an approval token or leave the workspace.

### REQ-BASELINE-RECOVERY

Continuous-run admission MUST name dirty checkpoint paths. A separate
baseline recovery MUST preview and, with exact approval, synchronize a
verified stale queue index entry with its already-published acceptance.
It MUST refuse ambiguous staging, dirty checkpoint worktrees, and retained
runs. It MUST NOT modify other index entries, the worktree, or Git history.

### REQ-SOVRA-WORKSPACE

The workspace MUST make a focused decision inbox available from its View
menu and a keyboard shortcut while idle and while work runs. Sovra MUST
replace Split only once browsing, choices, background, advisory discussion,
schedule-only resolution, dismissal, and live-run handling are ready. Until
then, the existing views and decision presentation MUST remain unchanged.
After cutover the ordinary Kvist view MUST announce waiting decisions and
where to open Sovra without displaying their choices or rationale. Explicit
headless decision inspection and existing durable evidence MUST remain
available. Switching MUST NOT pause or cancel work or change component focus
or drafts.

### REQ-SOVRA-INBOX

The operator MUST be able to find every task awaiting decision across the
project, distinguish an empty list from incomplete inspection, and select a
task without affecting it. Ordinary blockers MUST NOT count as decisions.
The inbox MUST remain responsive during a run, display newly published
decisions, and retain selection by task identity as rows change. Inspection
MUST NOT invoke inference or modify workflow state.

### REQ-SOVRA-READER

The operator MUST be able to compare actions and consequences, distinguish
advisory recommendations from confirmed facts, and open the retained decision
background in a full-area read-only Blad view. Long content MUST remain
readable and missing or historical evidence clearly labeled. Returning from
background or discussion MUST preserve the decision under consideration.
Terminal input and rendered evidence MUST NOT authorize an action.

### REQ-SOVRA-ACTIONS

An operator MUST be able to approve a reviewed, exact choice in Sovra without
copying tokens or starting work. Approval MUST use normal Kvist scheduling and
must not bypass intent review or execution policy. The operator MUST also be
able to explicitly dismiss an unnecessary decision and return only its task
to pending without changing dependencies, completing or withdrawing work, or
losing the reason and prior evidence. Leaving a screen MUST NOT act on a
decision. A successful action MUST return to the inbox without automatically
opening another decision or leaving Sovra.

### REQ-SOVRA-CONCURRENT

Unrelated running work MUST NOT prevent reading, discussing, approving or
dismissing a decision. A lock on the target MUST NOT prevent recording an
exact human approval for later application. Maerg MUST distinguish a queued
approval from a resolution, retain it across restart, and attempt it when
ordinary admission permits without stopping the run or starting another one.
Locks, exact input checks, attempt and checkpoint fences, and recovery MUST
still apply. Changed input MUST require fresh human review; interruption
MUST NOT imply completion or allow replay of uncertain effects. The UI
MUST keep the background run and advisory request controls separate.

### REQ-SOVRA-DISCUSSION

The operator MUST be able to ask a decision-scoped agent for clarification
in a Skott view without pausing work or leaving Sovra. Requests MUST be
explicit, bounded, and tool-free, and replies MUST be advisory and bound to
the decision they were requested for. Model or provider failure MUST NOT
disable local browsing or approval of an otherwise valid prepared plan.

### REQ-MODEL-MANAGEMENT

The CLI and TUI MUST share typed, filesystem-only inspection of configured model
profiles and role assignments, including actual registry/configuration sources,
enabled state, backend/provider/model identifiers, known capability evidence and
current-project role references. Inspection MUST NOT contact providers, execute
commands, expose credentials, or invent missing metadata.

The model library MUST provide searchable Add, Details, Check, Enable/Disable
and Remove actions. Add/check MUST reuse bounded Sav discovery/qualification
and explicit host-authority/billing acknowledgement; opening a menu is not
acknowledgement. Registry-backed disable/removal MUST mutate the actual selected
definition, preserve unrelated profiles and require explicit source/scope.
Referenced profiles MUST require reassignment/unassignment before disable or
removal. Shared/user mutations MUST warn about unknown external consumers;
removing a shadowing definition MUST disclose any newly exposed fallback.
Stale inspected definitions MUST be refused before writing. Writes MUST remain
bounded, validated and atomic, and MUST never approve protected task policy.
This human-requested settings refinement has an explicit advisory exception
while intent-review receipts are unavailable.

### REQ-RUN-COMPONENT

Bare `task run COMPONENT` MUST run the whole selected component: it
MUST iterate over the component's tasks in dependency order, running each ready
task, and MUST stop when there is no more ready work or execution cannot
safely proceed. It MUST NOT auto-resolve a decision or unblock a blocked task.
The command MUST respect the same locking, policy-approval, and
evidence guarantees as `task run`, and MUST leave durable task state for
explicit finalize or recovery when it stops at a blocker or decision.

### REQ-COMPLIANCE

Implementation work MUST NOT certify itself. A clean-slate documenter derives
`IMPL.md` without intended requirements, contract, or design. A separate
source-blind reviewer compares that record with intended artifacts and retains
every discrepancy for human arbitration.

### REQ-ADVISORY-DOCUMENT-REVIEW

For the target component-acceptance workflow, Kvist MUST authorize acceptance
through one of three explicit paths:

1. when project review is required, a current review receipt covering the exact
   digests of
   `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, and a canonical projection of
   task definitions from `TODOS.yaml`, plus explicit human acknowledgement; or
2. an explicit exception bound to the same exact digests; or
3. a visible, deliberate project `[review] required = false` opt-out.

Review MUST default to required when the `[review]` section or `required` field
is absent, and generated project templates MUST emit `required = true`
explicitly. The task projection MUST contain only `id`, `title`, `description`,
`context`, `purpose`, `expected_outcome`, `kind`, `depends_on`, and
`requirements`; it MUST exclude all `component` metadata plus task `status`,
`timestamps`, `blocked_reason`, and `recovery_state`. Generated intent drafts
MUST NOT be exempt. The review is advisory: no finding, score, or severity
threshold may require a change, block acceptance, or determine compliance. A
per-bundle exception MUST record actor, timestamp, reason, and exact digests. If
project review is required but no review agent is configured, Kvist MUST
require an explicit exception and MUST NOT infer a pass.

`component accept` MUST remain deterministic and local and MUST NOT launch an
agent or make a network call. A separate planned review operation MUST use the
existing shell-free, bounded, explicitly approved or acknowledged agent
execution path. Review context MUST be limited to the local intent set and
canonical task projection, `ROOT_CONTRACT.md`, and the immediate parent
`CONTRACT.md`; peer and parent internals MUST be excluded.

Advisory intent review, decision support, and task planning MUST start with
scope, the human question or review objective, and references to relevant
artifacts, not inline artifact bodies or full task projections. Models MUST
be able to request bounded, read-only excerpts of the exact scoped snapshot.
Evidence and context limits MUST be visible; an advisory report MUST NOT
imply that every artifact or clause was examined.
Optional AI repair MUST also start with artifact references and use bounded
reads of the frozen repair inputs; it MUST NOT embed artifact bodies up front.

Kvist MUST mint receipts from bounded execution evidence rather than accepting
model-generated receipts. Versioned receipts and redacted reports MUST be
stored under component-local `.kvist/reviews/` and MUST bind target digests,
scope, reviewer and authoring context identity when known,
provider/profile/model/tool identity, Kvist version, timestamp, bounded report
digest and path, and acknowledgement or exception. Raw transcripts and secrets
MUST NOT be retained. These files MUST be VCS-trackable but MUST NOT join the
five-artifact set, trigger component candidacy or staleness, enter task
context, or count as compliance evidence.

Project-level review of `VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`,
ADRs, and referenced native schemas MUST be addressed by a later project-level
acceptance surface rather than claimed as current component enforcement. The
gate MUST NOT be generalized to arbitrary Markdown files.

### REQ-OBSERVED-INTENT-PROPOSAL

Kvist MUST provide a planned `propose intent` or `derive draft` workflow that
reads an independently generated `IMPL.md` and writes no-clobber draft
`REQUIREMENTS.md` and `DESIGN.md` only. It MUST mark uncertainty, MUST NOT
claim to recover stakeholder intent, and MUST NOT generate a normative
`CONTRACT.md`.

Generated drafts MUST remain subject to human review, advisory AI review or an
explicit exception, acknowledgement, and normal acceptance. A separate
advisory comparison MAY report differences between `IMPL.md` and existing
intent without modifying either. That comparison MUST NOT use compliance
verdict vocabulary and MUST NOT count as compliance evidence.

The existing `reverse-discover` source-based onboarding pipeline remains
distinct. Any contract it generates is a non-normative draft.

### REQ-DECISION-SURFACING

Every task decision or execution blocker MUST have a bounded, redacted Markdown
brief, not merely a pointer to a JSON directory. Available agents MUST author
the explanation in their existing proposal/review response: situation,
design implications, alternatives and tradeoffs, recommendation with rationale,
and missing evidence. The host MUST add exact task/attempt and evidence
references plus instructions for choosing/approving an approach, requesting
clarification, rejecting with replacement instructions, and resuming safely.
Recommendations MUST remain advisory; suspected findings MUST NOT be presented
as established facts or approvals.

An independent review MUST NOT create a decision from a Boolean or prose alone.
Require a structured question, reason human authority is needed, two to four
distinct actions with their distinct consequences, and a recommendation with
rationale. Validate the structure and bounds after redaction. Source-only
compliance observations and intermediate evidence requests MUST remain
advisory. For delivery tasks, a final scoped source review, security audit,
or comparison MUST pause on a concrete material defect or unresolved choice
anchored to a requirement referenced by that phase. A reported blocker with
an invalid decision is an unusable delivery review, not a pass. Missing
evidence alone, style preferences and out-of-scope findings are advisory.
Previously ungrouped reviews retain their advisory handling of invalid
requests and findings other than genuine unresolved choices.
The host MUST give a final review a bounded selected-task brief
without exposing intent to the source-only compliance observer or source to
the comparison. Final reviews MUST consolidate repeated findings while retaining
their evidence limits. Keep these review phases tool-free.

When inference or verification fails, the host MUST retain a clearly labelled
diagnostic brief from observed errors instead of requiring another model call
or inventing design alternatives. Continuous-run scheduling/checkpoint blockers
MUST receive the same Markdown presentation. Summary persistence failure MUST be
explicit and MUST NOT erase the original cause, effects or recovery fences.
Existing JSON evidence MUST remain available. Summary generation MUST NOT
accept intent, choose an approach, clear a blocker or replay work.
Until full transcript rendering exists, output MUST name the specific Markdown
file. Historical briefs MUST remain distinguishable from the current state.
The requested presentation change has an explicit advisory exception while
review receipts are unavailable; independent observation/comparison is separate.

An agent MUST distinguish issues worthy of human intervention from those that are
not. A decision is worthy of intervention only when it substantially alters the
implementation, is not already covered by the component's `REQUIREMENTS.md`,
`CONTRACT.md`, `DESIGN.md`, or `TODOS.yaml`, and reasonably should be covered
there. Such a decision MUST stop the run and place the component in an
awaiting-decision state for further implementation until the human decides and
accepts or rejects the agent's proposal.

Issues that are not worthy of intervention — approach, style, minor refactors, or
decisions already covered by the existing intent — MUST NOT block the run. They
are recorded and left for the post-hoc advisory comparison of the independently
generated `IMPL.md` with the existing intent.

Before a model's `propose_decision` may pause work, it MUST identify the choice,
cite local intent, explain the uncovered impact and why work cannot safely
continue, and give distinct alternatives with consequences and an advisory
recommendation. The host MUST return a correctable tool result for incomplete
proposals, withhold that turn's mutations and acquisitions, and continue the
same attempt. A decision tool call MUST NOT serve as a completion report.
Tests MUST exercise a status report followed by ordinary completion and a
corrected genuine decision that pauses before effects. Existing host policy
escalations remain separate. This increment uses a scoped advisory exception
while review receipts are unavailable; it does not accept intent.

The agent MUST understand the purpose and policy of the Kvist-controlled intent
documents so it can judge coverage correctly. A proposal for a worthy decision
MUST be a no-clobber draft describing the decision and the proposed change, and
MUST be subject to human review and the normal advisory-review-or-exception
acceptance gate. An awaiting-decision component MUST NOT accept new
implementation work until the decision is resolved.

Accepting a proposal MUST propagate the decision to the durable intent before
work resumes. `TODOS.yaml` MUST gain every task required to implement the
accepted change. Prior implementation/review records MUST be identified as
historical evidence requiring fresh observation after follow-up, not rewritten
from the new intent. Human approval of a reviewed plan (or deliberate advisory
exception) permits its scheduled follow-up work; it does not claim the old
implementation satisfies the new intent. Independent source observation and
source-blind comparison follow implementation, before final human approval.
Accepting a proposal MUST NOT skip that final review gate. Evidence freshness
MUST NOT make the implementation work needed to restore freshness impossible.

### REQ-DECISION-AUTOMATION

Users MUST be able to invoke displayed decision responses by a short,
component-scoped number instead of copying plan IDs, approval hashes or full
commands. The host MUST bind each number to one exact typed command and show
its full expansion and effect before invocation. Options, apply-only and
apply-and-continue MUST remain distinct actions. Number invocation is the
explicit choice/approval; no further confirmation or model selection is needed.
Numbers MUST NOT be reassigned to new actions within retained shortcut state.
Tab completion and a local response list MUST expose numbers with descriptions.
Unknown, tampered, cross-component or stale responses MUST fail explicitly,
without falling back to a newer choice or widening execution. Existing exact
approval commands MUST remain available. Shortcuts MUST use native dispatch,
never shell execution or commands scraped from model Markdown. Authenticated
existing plans MUST be discoverable without generating another model response.
The human-requested shortcut change has an explicit advisory exception while
general intent-review receipts remain unavailable.

Users MUST be able to inspect open decisions, discuss them with an optional
tool-free agent, select any stable option or custom guidance, prepare an
agent-assisted or manually supplied typed plan, and approve/apply the exact
plan without editing queue YAML or separately accepting each changed file.
The agent MUST be able to propose bounded literal excerpt edits rather than
regenerate large unchanged documents. The host MUST require a nonempty unique
exact anchor, reject ambiguous matches/path overlap, materialize and validate
the complete candidate, and freeze its complete before/after bytes for approval.
Discussion and preparation MUST NOT change controlled intent or task state.
Options and conversations MUST be durable, bounded, explicitly advisory and
separate from independent compliance contexts. Missing agents MUST fail clearly;
inspection and manual plans MUST remain local.
Unknown serving metadata MUST NOT impose a fictitious small server context
limit on decision planning. Keep complete input within explicit local bounds,
report the unconfigured capacity, and respect a configured actual capacity or
the provider's explicit refusal; never silently truncate planning input.

Prepared plans MUST freeze exact before/after artifacts, decision/task identity,
evidence and source/context revisions, selected option/guidance, rationale,
intent-review feedback or an explicit exception, and continuation semantics.
The host MUST validate typed task edits, allocate lifecycle timestamps and
revision metadata, preserve completed work and attempt history, reject cycles,
unknown paths/fields, unsafe paths, ambiguous effects and pending checkpoints,
and refuse stale or tampered plans. Application MUST invoke no model.
One content-bound human approval MUST cover the whole displayed change-set
and review acknowledgement/exception. Changed inputs invalidate that approval.
Recommendations or discussions MUST NOT constitute human acceptance.

Application MUST use an exclusive component lock, same-directory atomic file
replacement, durable progress and retained original bytes, with idempotent exact
recovery after interruption. Multi-file replacement MUST NOT pretend to be a
single filesystem atomic operation. Every ordinary task/intent writer MUST
refuse a pending decision transaction. Optional continuation MUST use ordinary
approved execution, never replay an uncertain attempt, and schedule inserted
prerequisites before the resumed decision task. Resolving a decision MAY reopen
its known paused task to pending without claiming successful execution.
Completed source-derived evidence MUST NOT be rewritten from intent; the
decision record MUST identify evidence requiring fresh review after follow-up.

Rejecting a suggestion MUST be distinct from withdrawing work. A withdrawal
plan MAY archive only explicitly identified pending/blocked/awaiting-decision
tasks and their full affected dependency closure, never completed or live/fenced
work. It MUST preserve full task records and rationale in durable versioned
decision evidence, not mark withdrawn work completed. Source removal and changed
consumer guarantees require separately planned implementation/intent changes.
This conservative retirement record avoids adding success-shaped cancellation
to the existing five-state execution queue.

The human-requested change has an explicit advisory exception while general
intent-review receipts are unavailable. Per-plan review feedback or a deliberate
exception is required; independent observation/comparison remains separate.

### REQ-TASK-PLANNING

Operators MUST be able to turn an idea for one explicitly selected component
into bounded, reviewable work without a paused task, or import an equivalent
manual draft. A draft MUST establish covered clauses, bounded work and
observable, phase-specific evidence. New references MUST resolve within
allowed intent; historical entries MUST NOT require wholesale migration.
The host MUST construct ordered test, implementation, audit and compliance
tasks, retain the exact proposed changes and advisory review or deliberate
exception, and require explicit, exact approval before scheduling. Applying
MUST preserve existing task state and use the ordinary durable mutation and
recovery boundary. Planning and application MUST NOT execute tasks or accept
implementation. The preview MUST make the next operator action apparent.

Verification evidence and human acceptance MUST remain distinct from model
claims and queue status. Protected authoring SHOULD receive a focused task
brief without exposing peer or independent-review internals.

This development bundle does not claim a Kvist review receipt or component
acceptance. Runtime plans require their own advisory review or exception;
independent observation and compliance remain separate.

### REQ-HELP-GUIDANCE

Kvist MUST answer "what is this state, and what do I do next?" from the
command line and the interactive shell without external documentation. Status
output for every non-current component state MUST name the concrete cause —
for blocked components, each blocked task with its recorded `blocked_reason`
(truncated to a bounded first line) and each awaiting-decision task — and an
actionable next command, or, where the next step is a human decision, an
explicit pointer to the help topic that explains the state and its resolution.
Hints MUST be short, dense, and name real commands.

The maerg MUST provide `kvist help` rendering a short tour of the core
concepts (project, component, intent documents, tasks) and the component
lifecycle, plus named topics: the core concepts, the lifecycle with the exact
commands, and the durable task states with the legal transitions and the
command that achieves each. Topics MUST be selectable by name on the command
line with tab completion, and the shell's `help` builtin MUST accept the same
topics with completion. Every topic MUST end with a pointer to the deeper
documentation (`GUIDE.md`, `docs/command-set.md`, or a component's
`CONTRACT.md`).

An invalid task transition MUST report the legal transitions from the current
state together with a pointer to the task-states help topic. The `task run`
help MUST distinguish exact single-task execution from omitted-task continuous
execution and document checkpoint/decision/final-approval boundaries.

### REQ-SOFT-WRAP

Interactive shell output MUST fit the terminal width: long lines MUST be soft
wrapped at word boundaries before rendering, so that (1) boxed surfaces — the
welcome banner, the prompt/working/result stages, and bordered status reports —
keep their borders intact on every physical line, and (2) text blocks keep
their indentation, with continuation lines prefixed by the line's leading
whitespace. A `key: value` line (a word, a colon, and at least one space after
the leading whitespace) MUST wrap with its continuation lines aligned under the
start of the value, not the key. Wrapping MUST be a pure function of the text
and the probed terminal width, and ANSI styling MUST survive wrapping (a styled
span re-emits on every physical line it touches). Output that is piped, captured, or rendered
without a known width MUST be byte-identical to the unwrapped form so scripts
and stable report consumers are unaffected. Unbreakable words longer than the
available width MUST be hard-split at the width rather than dropped.

### REQ-SHELL-THEME

The interactive shell MUST render all presentation through a semantic color
palette of named roles (prompt, component, failure, indicator, border, dim,
six status hues, agent result, raised panel and selection surfaces) so no renderer hard-codes a
color, and MUST provide the built-in `dark` (default) and `light` themes.
The `theme` builtin MUST show a live in-terminal preview of every available
theme, and `theme set <NAME|PATH>` MUST switch the session theme immediately
for all subsequent rendering and persist the preference to `.kvist/theme`.
Session theme resolution MUST prefer, in order: the `KVIST_THEME`
environment variable, the project-local `.kvist/theme` preference, the user
preference at `~/.config/kvist/theme` (honoring `XDG_CONFIG_HOME`), an OSC 11
terminal-background probe (light when the probed surface is light), and MUST
fall back to `dark`; an unresolvable preference MUST warn and fall back
to detection, and a preference that names a spec file MUST load that file.
A user theme MUST be a TOML spec with a `name` (1-32 characters of
`[a-z0-9-]`), an optional `mode` (`dark` or `light`, default `dark`), and a
`[colors]` table mapping palette roles to a `#rgb`/`#rrggbb` hex color, a
named ANSI color, or a 0-255 index; a spec MUST NOT exceed 8 KiB, MUST
reject unknown roles, and an invalid, over-size, or unreadable spec MUST
fail with an actionable diagnostic without changing the session. The
plain-text degradation contract of `REQ-INTERACTIVE-SHELL` MUST apply to
every theme. Built-in dark/light palettes MUST use independent explicit RGB
colors, a deep near-black/clear white canvas and visibly distinct raised and
selected surfaces. Normal and secondary text MUST meet 4.5:1 contrast against
their built-in surfaces; meaningful UI edges MUST meet 3:1. State MUST remain
recognizable without color alone. The same palette MUST reach Blad and UI chrome.

### REQ-SCROLL-PAGER

Output that scrolls past the pager threshold MUST be paged in a built-in
full-screen pager that renders a one-column scrollbar on the right whose
thumb is sized proportionally to the output (never shorter than two rows)
and whose position reflects the current scroll offset, so the reader always
sees how large the output is and where they are inside it. The pager MUST use
the full terminal height: every content line occupies its own terminal row,
drawn at the left edge of that row, with the gutter and scrollbar reserved on
the right. The pager MUST
support at least: quit (`q`/`Esc`), one-line scrolling (arrows, `j`/`k`),
page scrolling (`PageUp`/`PageDown`), top/bottom jumps (`g`/`G`), and
mouse-wheel scrolling, and MUST fall back to direct printing when it cannot
take the terminal so no output is lost. Piped, captured, and width-unknown
output MUST never be paged.

### REQ-CONTRACT-VERIFICATION

Kvist MUST plan stable contract-clause locators, initially using existing
heading anchors. Explicit clause IDs MAY be introduced only through an
explicit format/version decision. Tests MUST be traceable to contract clauses,
and approved test execution evidence MUST feed a contract-clause traceability
report that identifies uncovered and failed clauses.

Tests are evidence, not proof. This report MUST NOT be described as code
coverage and MUST NOT replace compliance comparison of `CONTRACT.md`,
`IMPL.md`, and test evidence.

### REQ-CONVERSION-IMPORT

Conversion, reverse discovery, and repository import MUST preserve existing
implementation files, validate generated or imported artifacts before
activation, refuse ambiguous existing metadata, and make generated intent
explicitly draft rather than inferred truth.

## Quality requirements and constraints

- Rust stable edition 2024 is required. Prefer safe Rust; necessary, minimally
  scoped unsafe exceptions must satisfy the root contract's justification,
  safety-invariant, targeted-verification, and independent-review rules.
  Retain current compile-time unsafe guards unless deliberately approving
  such an exception; this policy does not authorize their broad removal.
- Executable support is Linux-only until independently tested platform
  boundaries exist.
- Core inspection and lifecycle operations perform no hidden network or model
  invocation.
- Advisory document review, observed-intent proposal, and contract-clause
  traceability are target requirements, not claims about the current CLI.
- Multi-turn agent execution, bounded whole-project reading, decision-driven
  awaiting-decision states, and the `propose_decision`/`request_dependency`
  tools (request, policy evaluation, and run-harness pause) are implemented and
  claimed by the current CLI. Automatic exact dependency-request fulfillment
  remains an explicit unmet target; protected requests fail closed rather than
  invoking a host package-manager fallback.
  Whole-component-minus-exclusions writing scope (write at the component root
  for `Cargo.toml`/`deny.toml`) remains a target requirement.
- Configuration is limited to 64 KiB. Component Markdown and YAML artifacts
  read by the maerg are limited to 1 MiB.
- Traversal depth, directory count, component count, entries per directory,
  path length, subprocess duration, and output are explicitly bounded.
- Writes use regular non-link paths and synchronized no-clobber or atomic
  replacement appropriate to the operation.
- Output, ordering, hashing, and canonical queue serialization are
  deterministic.
- Inputs and imported content are untrusted and invalid semantics fail
  explicitly rather than being ignored or repaired.
- Package-source origins, dependency files, archives, manifests, lockfiles,
  build scripts, and caches are untrusted and require explicit bounds and
  provenance.
- VCS paths, refs, index state, commit messages, signing configuration, hooks,
  and concurrent repository changes are untrusted execution inputs.
- The dependency graph remains small and justified for a local single-binary
  CLI.

## Acceptance and traceability

Each implemented `REQ-*` item requires unit or integration evidence appropriate
to its boundary. CLI and filesystem workflows require integration tests; pure
schema and transition behavior require unit tests; Linux sandbox and process
behavior require native boundary tests. Tests provide evidence rather than
proof. Security audit and independent compliance review are mandatory terminal
tasks for each deliverable chain.

The system decomposition and authority direction are defined in
[`../ARCHITECTURE.md`](../ARCHITECTURE.md). Consumer-visible behavior is
defined in [`CONTRACT.md`](CONTRACT.md), private realization in
[`DESIGN.md`](DESIGN.md), and standards alignment in
[`../docs/standards.md`](../docs/standards.md).
