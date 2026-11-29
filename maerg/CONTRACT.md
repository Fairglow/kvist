<!-- kvist-contract-version: 1 -->

# Kvist Maerg Contract

## Native Cargo admission

Named registry aliases are explicit request metadata, never host configuration
or network grants. Their Git/sparse protocol is derived from exact locked source
prefixes matching the approved index origin; mixed protocols are rejected.
Unused aliases choose sparse for a slash-terminated origin, Git otherwise.
Galla materializes only these registry tables in the private administrative home.

Noncanonical native sources may require real offline/locked metadata admission.
Configured admission uses the exact `cargo metadata --offline --locked
--format-version 1 --all-features` command with read-only native endpoints,
private scratch and network denial. It returns actual bounded metadata stdout
for locked-source validation, not a receipt-derived success. Ordinary authoring
can select safe source-only roots without certifying their present contents;
native offline Cargo establishes actual resolution.

## Native package-manager acquisition

The common host-tool adapter uses optional `.kvist/vendor.toml` time/output
budgets and Sav's bounded no-retry supervisor. Native Go graph/cache routines
retain their separately documented fixed budgets. Failures retain
native status or underlying I/O/timeout cause and the last bounded redacted
diagnostic. `KVIST_LOG=info` exposes non-secret acquisition phase messages.
pnpm installs with a frozen lock directly into `.kvist/vendored-js`; existing
project store material is reused by pnpm without a recursive global-store copy.
`node_modules` installation remains separate useful materialization. Missing
optional uv permits the standard Python installer; a present broken uv command
fails explicitly rather than silently selecting another installer.

## Native Go module cache

Go uses explicit absolute `GOMODCACHE`, otherwise bounded `go env GOMODCACHE`.
Parent traversal is refused; missing cache paths resolve their existing ancestor
before authority checks, including aliases through an ancestor symbolic link.
Filesystem root, the host home and ancestors of the project are refused as
cache roots, rather than turning a cache selection into a broad host mount.
Explicit provisioning runs `go mod download` against that native cache and
refuses changes to `go.mod` or `go.sum`, retaining acquired material on failure.
It does not create or refresh project `vendor/`, copy module sources or generate
extra checksum manifests.

The aggregate report identifies the native cache and a combined digest of
`go.mod` plus `go.sum`. Present declared modules require native expanded
metadata and matching package `ziphash`, without a partial extraction marker.
This is not a complete transitive graph or source-content attestation.
Local replacements are not supported by this topology; remote replacements
select their declared native module identity.
Go workspace discovery is disabled (`GOWORK=off`); this backend binds the
selected local `go.mod`/`go.sum`, not undeclared workspace peers.
Offline mounts expose only the native module cache, when present, at
`/workspace/go-modules`. The verification command is
`go test -mod=readonly ./...` with proxy/checksum-service networking disabled,
local toolchain selection and private writable compiler scratch.
The native Go profile sets `GOMAXPROCS=2` and `GOFLAGS=-mod=readonly -p=1` so
cold compiler work fits the existing process ceiling without broadening grants.
The isolated Go helper currently uses fixed 30-second inspection and 900-second
acquisition limits with a 1 MiB capture limit, not the common vendor budget file.
These approved local Go and package/configuration repairs are exceptions to the
shared Rust extraction's unchanged non-Rust baseline; they do not introduce a
shared non-Rust provider API.

## Native Rust language strategy

Default language enforcement selects the operator's native Cargo home and
obtains the common provider's source-only view. Canonical catalogues supply
reports; noncanonical source mapping requires actual offline native admission
through the frontend helper, using the supplied sandbox configuration.
`LanguageStrategy::enforce_with_sandbox` carries that context and defaults to
ordinary enforcement for non-Rust strategies. Direct context-free Rust
inspection refuses noncanonical admission instead of silently running host
Cargo. Recorded lock admission is a hint, not readiness. It does not gate on
directory-export state. The aggregate enforcement's `vendored_dir` names that
native home, not `.kvist/vendored`. Its read-only mounts contain only available
native `registry` and `git` subdirectories at `/workspace/cargo-registry` and
`/workspace/cargo-git`; a path-only graph may need neither. No generated
source-replacement configuration or full-home/credential mount is returned.
Mount identities use the checked lock digest. Catalogue presence is not
immutable readiness or integrity attestation; protected callers retain their
separate native readiness obligations.

The strategy's infallible `vendored_dir` location helper remains the explicit
directory-export location; runtime consumers use the enforcement report's
native location and mount plan instead.

## Non-Rust offline cache preparation

JavaScript provisioning precedence is also the lock/mount identity precedence:
`pnpm-lock.yaml`, then `yarn.lock`, then `package-lock.json`. Python, JavaScript
and Conan preparation does not rewrite identical generated offline
configuration. Changed regular configuration is atomically replaced;
configuration links and special files are refused without following them.
Package-manager-native integrity metadata is retained; no additional file
checksum inventory is generated.

Non-Rust readiness currently checks coarse material presence and computes the
current lock digest for mounts. It does not compare that digest with a
previously provisioned receipt or prove package-by-package completeness.
[`../docs/offline-dependencies.md`](../docs/offline-dependencies.md) explains the language-specific stores,
materialization requirements and deferred acquisition work.

## Failure diagnostics

Sandbox failures name the configured runner without implying that every
preparation failure means the executable is missing. Cargo context and shared
Rust resource errors identify the affected path, observed invalid condition
and underlying OS/parser cause where available. Invalid source entries remain
rejected; a socket/FIFO diagnostic recommends moving runtime data outside the
selected source tree after stopping its owner, not automatic deletion or host
fallback. Metadata size/link/stability checks and all existing bounds remain
effective. Configured vendoring retains these causes in its outer error.
Configured fetch errors also name cancellation, elapsed-time/capture limits or
exit status, with at most 4096 UTF-8-safe bytes of captured stderr (stdout when
stderr is empty). Allowed environment values are redacted and terminal controls
made inert before that excerpt is bounded; truncation is explicitly marked.

## Shared Rust dependency mechanics

The common provider is `roetter/CONTRACT.md` (ADR 0017). The public maerg
catalogue module adapts/reexports its existing types and error domains; Rust
operator provisioning uses the same native cache backend as Skott (ADR 0020).
Configured acquisition failure is explicit and does not fall back to host
Cargo. Explicit human provisioning with no acquisition configuration remains
host-authorized. Protected fulfillment refusal and non-Rust behavior are
unchanged. Default preparation does not run `cargo vendor` or emit a directory
source replacement; project `.cargo/config.toml` remains untouched. Explicit
custom directory destinations retain the separate portable export transaction.
The closed configured-fetch workspace contains the exact bounded manifests and
lock plus empty regular target placeholders for the workspace and declared
in-project path dependencies. Source contents, component intent and host Cargo
configuration/credentials are not exposed. Existing declared-resource bounds
apply; unsupported layouts fail explicitly. Approved alternate registry
definitions are generated from acquisition policy. Fetch uses exactly
`cargo fetch --locked`; changed lock bytes are rejected before readiness.
The standalone explicit host operator command remains separate authority, not
fallback or protected model fulfillment. Native cache availability and active
native operations gate protected inspection and prepared Rust resources.
Configured Git fetch requires an exact approved HTTPS repository and full
immutable revision in both manifests and the lock; unsupported transports,
branch/tag-only declarations and unapproved bindings fail before fetch.
Authoring a standalone child with no root lock or managed Rust state retains
an empty native offline source view rather than requiring nonexistent root metadata.
`kvist vendor [PROJECT_DIR] --force` refreshes native readiness without erasing
operator caches. `CARGO_HOME`, or `HOME/.cargo` when absent, selects operator
native storage; recorded receipt paths never grant source authority.
Both applications reuse native registry/Git data, small lock-bound metadata
and optional `.kvist/vendor.toml` policy. Protected Cargo verification is exactly
`cargo test --offline --locked`, with denied network and read-only data mounts
at `/workspace/cargo-registry` and `/workspace/cargo-git` when available.
Administrative `CARGO_HOME` is writable at `/workspace/scratch/cargo-home`;
only sandbox-native links connect it to data mounts. No whole home,
credentials or host Cargo configuration are exposed. Acquisition grants those
same data roots writable explicitly, preserving incremental downloads; it
does not request an unsupported immutable-generation promotion.
Readiness inspects bounded metadata/presence, not source file contents or
origin attestation. Cargo owns native source resolution and archive verification.
Old directory-export interruption fences remain untouched and are not authority
for the independent native path. Missing data fails clearly without task fetch
or host fallback. This exact human-approved bundle has an advisory exception
while review receipts are unavailable; acceptance is not recorded.

## Shared registry configuration (ADR 0015)

`[agent.registry] path = "..."` selects a shared Sav registry relative to the
configuration file. `[agent.roles.ROLE] profile = "NAME"` binds a shared named
profile, with role policy remaining local. No provider/model facts are copied
by setup. Selection is resolved once while loading configuration; exact registry
source bytes contribute to the configuration digest. `resolve_role_profile`
and `resolve_named_profile` expose pinned typed backend data to the execution
host. Each shared role also retains its `resolved_profile` snapshot in the
serialized approval input. External-agent refusal for protected tasks remains mandatory; parsing or
qualification never grants process authority.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Boundary and ownership

- **Component ID:** `kvist.maerg`
- **Contract IDs:** `kvist.cli/v1`, `kvist.artifacts/v1`
- **Owner:** Kvist root component
- **Consumers:** human CLI users, scripts, future editor/web integrations, and
  child component workflows

Protected tool stagnation consumes the shared Sav `ToolLoopTracker` mechanism
with local broker outcome/revision evidence. New observations and verified
component revisions permit useful progress; routine successful output cannot
replenish corrections. A batch supplies one bounded correction opportunity,
complete result pairing and retained decisions, without replaying effects.

The component owns Kvist project and component artifacts, CLI dispatch,
validation, discovery, task policy and lifecycle, context selection, sandbox
approval, and durable evidence. It does not own model-provider wire protocols,
generic command supervision, or reusable provider profiles.

## Provided interfaces

The command and diagnostic surfaces below expose project workflow without
delegating task approval or effect authority to their clients.

### Live task diagnostics and controls

Native startup makes one optional serving-capacity probe bounded to one second
and one tenth of remaining task time. Provider capacity takes precedence over
configuration. Missing capacity, HTTP 404/405/501 and transient availability
failures continue with a stderr/journal warning. Malformed metadata, other
persistent errors, cancellation and recording failures remain errors.

When capacity is unknown, a configured limit is only a local hint. Without a
hint, the local working budget is
`max(65536, estimated_initial_request + response_reserve + 8192)`, capped at
1,048,576 tokens. The reserve is explicitly configured or 8192. This is a
provisional compaction budget, not a claim about the server's context window;
the server may reject it explicitly. Confirmed rejection starts a fresh
model conversation within the same protected attempt; the predecessor's
generation boundary is recorded in the private run journal. If estimated initial input, reserve and
8192-token history headroom exceed that ceiling, startup fails explicitly
instead of silently reducing headroom or truncating input.
After the first valid tool turn, any unconfirmed budget (including a configured
hint) gets one post-load probe of the same selected model under the same time
bounds, before dispatch.
A provider result updates the live context and automatic output reserve for the
continuing attempt without clearing history. If metadata is still unavailable,
the task retains its configured or provisional budget. When a provider-confirmed
or configured budget below 65,536 tokens takes effect at startup or post-load,
Kvist warns and records the source and recommendation, without changing the
value or blocking inference solely because of its size. Known capacity retains
the configured reserve or `min(8192, max(1, context/4))`. Diagnostics identify configured,
provider or provisional budget provenance, estimated initial input, reserve and
remaining wall time. Neither discovery nor fallback changes approved limits.
For an embedded task, the Kvist harness line identifies the selected task and
its live phase; the Skott line uses the standalone metrics and does not treat
a context rollover as a task result. Task token totals include automatic
follow-up prompts; context occupancy still describes only the current conversation.
Explicit command-endpoint profiles retain their existing 8192-token local context
and 1024-token output reserve without a metadata probe (`source: default`).

Protected native authoring has no implicit generation or whole-task wall limit.
When set, role `timeout_seconds` is a hard whole-task budget of 1–2,592,000
seconds (30 days). Explicit `token_limit` remains cumulative. Tool-free reviews
retain a 7200-second default. Each sandboxed authoring effect has at most 1800
seconds, or the remaining approved task time if shorter. Timeout terminates
that dispatch; an uncertain effect is retained for reconciliation, not replayed.
Changing role budgets changes approval input and requires normal policy
reapproval. Guidance does not reset these approved budgets.
Delivered guidance renews model-generation attempts. Individual model requests
retain the transport's independent 24-hour ceiling, including explicit endpoint
profiles; shared profiles may impose shorter per-attempt deadlines.

Role `max_output_bytes` defaults to 16,777,216 and accepts 1–16,777,216 bytes.
It bounds each complete model HTTP response (including SSE/JSON overhead and
reasoning), each sandbox effect's combined stdout/stderr capture, and the
retained redacted agent log. These are byte ceilings, not token allowances.
Explicit configured values are never raised automatically. Startup reports
the role task timeout, effective per-request deadline (clipped to task time and
the profile deadline), and response-byte ceiling on stderr and in a synchronized
`execution_limits` diagnostic event. Output overflow names the byte budget and
role configuration, requires policy reapproval after changes, and never retries
the oversized response or replays the task.
Large streamed text deltas are split into ordered, lossless redacted text
records without increasing the journal's 64 KiB record bound.

After 15 minutes without a confirmed file change, at the next safe model-turn
boundary Kvist directs the model to the next unmet requirement or focused
read-only question, not to make a gratuitous edit. After a second interval
without confirmed changes or after eight repeated-tool interventions, Kvist
opens a fresh model context in the same attempt. A confirmed change or
delivered operator guidance resets the interval and the intervention count.
The time-based heuristic applies to read-only work too; it is not a judgment
that the investigation failed. The original task and latest operator guidance
carry forward, not prior tool results; completed effects, retained history,
budgets and tool-loop tracking remain intact. No call is replayed. A redacted
notice is presented live and recorded. An explicitly approved budget still
stops on exhaustion.

`list_files` collects at most 4096 directory entries to examine per call, checks a
cooperative five-second deadline during traversal, and returns at most 512
entries through depth eight. Hitting a result or depth limit is marked in the
listing. Hitting the scan bound returns a failed tool result with guidance to
use a narrower path, not a purported complete listing.
The host cannot preempt a single blocking filesystem syscall. Protected tools
do not accept shell commands or arbitrary host search roots.

`search_files` takes an explicit component-relative `path` (file or directory),
a nonempty single-line literal `query`, and an optional literal `file_pattern`
path filter. It reports matching paths and 1-based line numbers. Across search
calls in one tool turn, the broker stops at 10,000 directory entries, 8 MiB of
file data, or two seconds of cooperative scan time. Each result shows at most
32 matching lines. Search skips excluded paths, symlinks, nonregular files,
non-UTF-8 files and files above the broker's ordinary read bound. Limited or
skipped coverage is reported; narrow the scope or use `read_file` on a known
file. Search inspects on-disk files, not virtual intent snapshots; use
`read_file` with the exact approved path for frozen intent. No shell is involved.

Explicit cancellation is carried into an executing sandbox effect and
terminates/reaps its owned process group; steering alone never cancels that
effect. The sandbox execution API exposes an additional explicit-token entry
point while existing callers retain signal-only behavior. A token already
cancelled refuses to spawn; cancellation never authorizes replay or implies
rollback.

`task run --allow-control` explicitly enables a private ephemeral local control
capability for each selected protected run. Without it the run has no control
socket. The command reports the diagnostic `*.events.jsonl` path and, only when
enabled, the control socket on stderr. These paths do not grant a workspace
executor. Journals use `sav::observation` version-one envelopes and contain
redacted model/broker/effect lifecycle events as they occur. A synchronized
dispatch record precedes every effect, and recording failure aborts later
effects. Existing canonical attempt evidence remains separate.

Configured literal redactions apply to diagnostic metadata and observed text,
including model names and tool identities. Journal run identities are derived
digests, not raw task text; protocol event tags and private filesystem paths
remain administrative identifiers.
Shared-registry role `redaction_values` applies to review sinks, including
JSON-escaped model report strings; redaction precedes diagnostic serialization.

`cancel` requests cooperative termination and retains observed/unknown effects.
`guide` queues bounded supplemental human guidance for the next safe boundary;
it never edits intent or changes a grant. Only an explicitly enabled run can
accept controls. Guidance is recorded before it reaches model context, all
pending assistant calls receive results, and the original wall/token/turn
accounting is retained. Completion closes the control capability. There is no
automatic replay/resume. An observer never needs control access.
Tool-free independent reviews expose the same live journals, standard task
logs, streaming and opt-in cancellation. They explicitly reject `guide` without
injecting or recording its text, because guidance would violate their
clean-slate context boundaries. Ctrl-C cooperatively cancels quiet inference.

The native authoring request starts with a task identifier and artifact paths.
`TODOS.yaml` is strictly validated in full. Its authored task fields,
including regression selectors, are kept exact; `context` records the curated
task-specific starting facts and `requirements` the explicit clause links.
The task definition and direct prerequisite observations are accessible at
`TASK_BRIEF.json`. Initial instructions name it and the available paths;
neither authored prose nor linked clause text is inserted. The brief excludes
unrelated tasks and queue lifecycle history. A prerequisite observation is not
current verification.
Startup reports the initial message-text budget (8 KiB including JSON escaping;
tool schemas and request framing separate). Overlong instructions fail with
guidance instead of being truncated. Repair instructions identify the failure
and expose bounded, redacted output via `read_file` at
`VERIFICATION_DIAGNOSTICS.txt`; output is not copied into the repair prompt.

Use `read_file` with a line range or literal search for the full selected local
documents (`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `IMPL.md`) or the exact
selected virtual path `/workspace/context/ROOT_CONTRACT.md` and, when present,
`/workspace/context/PARENT_CONTRACT.md`. These reads use the same validated
snapshot as the brief, without write, list, or arbitrary absolute-path access.
Selected inputs, including the separate `TODOS.yaml` used for projection, are
bounded to 1 MiB per file and 4 MiB total. Reads reject links, non-regular files,
traversal, invalid text and size overflow.
Profile token limits cover the cumulative run, including
conservative reservations for unknown/interrupted attempts. Known provider
usage remains distinct from those estimates. Errors and cancellation retain
known usage and observed or uncertain effects; they do not authorize replay.

Completed llama-server responses expose the available measured prefill and
generation durations and rates, with cached input separate, in the protected
run's diagnostic journal and CLI/embedded detail. Local history compaction
reports elapsed preparation time separately; it is not model work. Providers
without timings do not acquire estimated provider timings or new API calls.

Protected model-requested dependency fulfillment currently fails explicitly:
there is no exact request-to-lock binding and no mediated vendor-repack
contract. A ready unrelated registry is not fulfillment. No host package-manager
fallback is allowed. The broader automatic-acquisition target remains unmet,
not certified or silently waived; explicit human `kvist vendor` is separate.

### Command surface

The `kvist` executable provides (the authoritative design is
[`docs/command-set.md`](../docs/command-set.md)):

- _(no arguments)_: on capable interactive stdin/stdout, open the workspace;
  redirected invocation retains a finite project overview or top-level help.
  Global `--json` always retains its finite machine-readable response.
- `shell [PROJECT_DIR]`
- `init [PROJECT_DIR]`
- `convert PROJECT_DIR`
- `import REPO_URL [--branch BRANCH] [--component PATH] [DEST_DIR]`
- `reverse-discover PATH`
- `doctor [PROJECT_DIR]`
- `repair [PROJECT_DIR] [--dry-run] [--salvage] [--reset PATH]...
[--clean-slate] [--component-root PATH] [--backup-dir PATH] [--approve SHA256]
[--ai PROFILE] [--proposal PATH]`
- `status [COMPONENT_DIR|PROJECT_DIR] [--project PROJECT_DIR] [--details]
[--format overview|text|json] [--only-documents] [--only-impls] [--unfinished]`;
  default human output is one compact table row per component. A component
  argument selects exact-component details; `--details` shows all details in
  project scope and never overrides an explicit component filter. Artifact-only
  filters imply details. Native `text`/`json` retain their version-one shapes.
  `--project` separates project selection from component selection; positional
  project directories remain supported, while literal `.` selects the root
  component. Unknown component arguments fail explicitly. Global project
  problems remain visible even in a component-scoped report.
- `tree [PROJECT_DIR]`
- `component new COMPONENT_DIR`
- `component validate [COMPONENT_DIR]`
- `component accept [COMPONENT_DIR] [--commit] [--message TEXT]`
- `component commit ACCEPTANCE_ID`
- `task next [COMPONENT_DIR]`
- `task transition [COMPONENT_DIR] TASK_ID STATUS [--reason TEXT]`
- A delivery task has one public ID (`item` on its durable phase records).
  Its current phase is the first incomplete phase in queue order; after all
  phases complete, the task is complete. `task next`, task listings and
  completion use public IDs. Logs, decisions and recovery resolve the
  applicable phase or attempt under that same ID. Manual `task transition`
  can block or reopen a delivery task's current phase, but cannot start or
  complete it; those states belong to the supervisor and verification gate.
- `task run [COMPONENT_DIR [TASK_ID|N]] [--stream] [--allow-control]`: an exact
  TASK_ID runs only that task, advancing serially until completion or a pause.
  Internal phase IDs are not selectors. A bare positive integer N runs the Nth ready
  task (1-based, the same ordering the `tasks` listing numbers). Without a
  target, execute ready tasks continuously in queue order, without
  confirmation. Omit the component too for project-wide selection. There is
  no `all`, partial-ID matching, or separate whole-component command.
- `task log [COMPONENT_DIR] TASK_ID`
- `task replay SESSION_JSONL [--max-turns N]`
- `task approve-policy [PROJECT_DIR]`
- `task unlock [COMPONENT_DIR] [--force]`
- `task recover [COMPONENT_DIR] TASK_ID ATTEMPT_ID --disposition execution-did-not-start`
- `task finalize [COMPONENT_DIR] TASK_ID ATTEMPT_ID DISPOSITION [--commit]
[--reason TEXT]` with DISPOSITION `accept` or `block`
- `vendor [PROJECT_DIR] [--vendored-dir PATH] [--force]`
- `toolchain [PROJECT_DIR]`
- `prompt` with one explicit prompt source or redirected input, optional
  `--role`, `--model`, and `--reasoning-effort`
- `agent setup [--force]`
- `agent list`
- `agent show MODEL_NAME [--registry PATH]` (bounded, credential-free offline
  details, source revision, capabilities, references and removal fallback)
- `agent enable MODEL_NAME --registry PATH --expected-revision DIGEST [--global]`
- `agent disable MODEL_NAME --registry PATH --expected-revision DIGEST [--global]`
- `agent remove MODEL_NAME [--global] [--registry PATH]
[--expected-revision DIGEST]`, or `agent remove --all [--global]`
- `agent role list`, `agent role set ROLE MODEL_NAME
[--thinking-effort EFFORT | --inherit-effort]
[--expected-revision DIGEST] [--profile-source PATH --profile-revision DIGEST]
[--global]`, and `agent role clear [ROLE] [--all]
[--expected-revision DIGEST] [--global]`
- `agent check [--global]`

Registry enable/disable/removal requires the exact source and its inspected
revision. Config-local removal accepts a configuration revision pin and does
not delete registry definitions. Disable/removal refuses known role references;
unassignment is separate and never silently clears other roles. `--all` resets
the selected local agent configuration, not the shared registry. First project
role edits preserve effective inherited bindings and resource policies, or
refuse a fork that cannot preserve them safely. Scope inspection resolves
available profiles in the selected project/user scope; user edits never assign
a project-only definition. Outside an initialized project, role pages start in
user scope, matching the CLI's agent-command fallback. Known unsupported non-`none` reasoning overrides
refuse without writing; unknown capability support remains explicitly unknown.
Role-based requests use an explicit prompt `--reasoning-effort` first, then the
role's `thinking_effort`, then the selected profile's configured baseline, then
`xhigh` (`none` when the profile declares thinking unsupported).
`--inherit-effort` removes only the role override; omitting both role-set flags
preserves it. The workspace can assign a model and effort in one write.
Providers and external command templates determine whether they honor effort.
Protected runs bind the effective effort in execution approval.

- `completions SHELL`
- `help [TOPIC]` with TOPIC one of `concepts`, `lifecycle`, `task-states`
  (tab-completable); no topic renders the guided tour listing the available
  topics

**Context resolution.** Project-level commands resolve the project root by
walking upward from the current working directory to the nearest directory
containing a regular `kvist.toml` (an explicit `PROJECT_DIR` argument always
wins and is interpreted relative to the current directory). Component-level
commands take an optional `COMPONENT_DIR`: when omitted, the nearest
discovered component containing the current working directory is selected; when
given, it is interpreted relative to the project's component root, and absolute
paths outside the project are rejected. `component new` keeps its required
directory. `task run` is an exception to the component fallback: its editable
shell prefill is an explicit argument, and removing it selects project scope.
Literal `.` still selects the root component, not the entire project.
Failing outside a project names the missing marker and suggests
`kvist init` or an explicit directory.

`task run` without TASK_ID repeatedly reloads the queue and executes the first
dependency-ready task. It works without terminal input. Successful continuous
implementation execution plus verification completes execution, not acceptance,
and does not require `task finalize` between tasks. A decision pauses only
the task awaiting it and its dependents. Unresolved effects and failed
checkpoints stop the run; nothing is automatically unblocked or accepted.
An all-completed queue durably awaits component approval.
Explicit single-task implementation runs retain their finalization surface.
Project-wide execution visits components with current intent and ready work
in path order, including those with task-level blockers. It proceeds to the
next component when the current one completes or has no ready work because
of decisions or blocked tasks. It checks for newly ready work before reporting
project-wide exhaustion. A durably blocked task after an ordinary, fully observed
verification failure or a repetitive, tool-free review failure does not stop
independent work; the run reports the blocker without marking the task
complete, asking for a decision, or replaying the task. The same rule applies
to an explicit authoring blocker when evidence is durable and all effects and
interrupts are accounted for, and when ordinary verification repairs exhaust
their allowance or repeat an unchanged failure. Before blocking a
task on output-token truncation, Kvist discards the incomplete turn and
tries a focused fresh-context correction if the shared allowance permits.
Exhaustion of the shared correction allowance for truncation or repetitive
authoring is task-local under the same evidence and interruption conditions,
including during repair of an ordinary verification failure. A recognized
llama-server grammar-stack error also uses this disposition after at most one
fresh-context correction in the same authoring and repair sequence, charged to
the shared correction allowance. Other provider and protocol failures do not
qualify for this correction. Failure briefs give recovery actions, not
approval actions for the failed task. This does not change response-byte caps
or allow unverified completion. Before blocking a
repetitive review, Kvist can regenerate the current request once within the
same review with the same evidence and a corrective instruction, if approved
limits allow it. Shared execution
failures, cancellation and uncertain effects still stop execution. Project
scope skips and explicitly reports a component fenced by a retained ledger
definition mismatch or a local admission failure such as a held lock,
unresolved attempt or dirty new checkpoint scope; naming that component still
returns the error. A ledger
that fails authentication is an error in either scope. A continuous run that
exhausts runnable work after reporting these task-local blocks or skips exits
zero, not as evidence of completion. JSON includes these reports in `message`.
Results count tasks awaiting decisions in the selected scope, not dependent
tasks or other blockers. Project-wide results include decisions in eligible
components skipped because they had no ready or runnable work and name the
corresponding `kvist decision COMPONENT_DIR` commands. Decision resolutions are explicit
and still require the component operation lock. With `--json`,
`component_dir` and `task_id` are `null`
for a project-wide run. A retained run with all tasks completed is eligible
for finalization even with no ready tasks; it can also be retried explicitly.
Newly authored unfinished work after an awaiting-approval run starts a fresh
run from the current clean checkpoint baseline under current approved policy;
previous work is neither replayed nor implicitly accepted. A retained
nonterminal run cannot change commit policy.
Streamed task commands do not run a competing terminal spinner.
Long result lines wrap without discarding error details or command arguments.

`[task_run] commit = "item"` in `kvist.toml` is the approval-bound default;
`"task"` checkpoints after each task completes in a continuous run,
`"component"` checkpoints once after all work, and `"manual"` never commits.
The TUI Workspace menu exposes **Auto-commit**, with all four settings and
the current selection. Selecting a different setting writes `kvist.toml`;
it does not approve policy. Run `kvist task approve-policy` after reviewing
the change. Explicit single-task implementation finalization is unchanged.
Checkpoint Git/signing subprocesses have a five-minute per-command deadline
and honor cancellation; stalled signing stops clearly without replaying tasks
or bypassing signing policy.
`item` is the explicit shared public ID for a delivery task's phase records;
the scheduler does not infer a delivery task from a phase-ID prefix.
Completed historical work is not rewritten or recommitted. A delivery task may
have multiple implementation or public-contract test phases with different
briefs. Automatic item checkpoints wait for every phase of that delivery task,
and approved component verification must pass before any phase completes.
Checkpoints are local, unaccepted work, never pushes or intent acceptance.
When continuing independent work or adopting changed definitions would make
changes from an unfinished checkpoint group unattributable, item/task
checkpoints are deferred into one local checkpoint once that component
completes.
While unfinished, the ledger stays paused with its baseline and deferral
retained; independent completed tasks are not replayed or checkpointed
separately on resumption.
The host retains a bounded run ledger under component `.kvist/continuous.json`
with baseline files, pending checkpoint and final awaiting-approval state.
Only changed approved source/test paths and host-owned workflow evidence enter
a checkpoint. Overlapping dirty/staged files are refused before execution;
unrelated work and staged changes are preserved. Commit failure retains the pending checkpoint; repeating `task run COMPONENT_DIR`
retries it without rerunning tasks.
Before resuming a retained run, Kvist checks its recorded Git baseline.
It can re-anchor a verified baseline to an advanced tip and preserve only
the remaining exact delta. Overlapping staging, conflicting files and an
invalid recorded baseline are not absorbed into new commits. A known
pre-publication conflict is a component checkpoint blocker, not a task
failure or decision. Status, including `--unfinished`, shows it even with
no ready tasks. Project-wide execution reports the local blocker and
continues eligible peers.
If all attempts are reconciled but finalization finds a different file effect
digest and no prepared commit, it fences that component for explicit review
without recording the newer files as execution effects.

`recover COMPONENT_DIR run` inspects retained continuous state without
starting a task. It names the held operation lock, exact prepared checkpoint,
or clean baseline when available. `--approve SHA256` applies the matching
preview: either finish the exact prepared checkpoint (publish its existing
commit, never create a new one) or close the run and archive its exact ledger.
`--archive` requests preservation and closure instead of publishing a checkpoint,
including for an unreadable or unauthenticated regular ledger within the
recovery byte bound. This requires a clean checkpoint scope and no unresolved
attempt or decision transaction. It does not assert that historical effects
are absent. A live or stale operation lock is never removed by this command.
An unsafe path or unsatisfied precondition produces a diagnostic and recovery
guidance, not an approval token. Archive-only closure leaves Git unchanged.
Neither action changes task statuses, accepts work, or starts a run; the
next run uses normal admission.
`recover COMPONENT_DIR run --keep-work` archives the exact authenticated
ledger and replaces it with a fresh paused run against the reviewed current
files and queue, even when the checkpoint scope is dirty. It refuses a prepared
checkpoint or unresolved attempt. Automatic checkpoints are disabled for the
replacement run; the configured policy is not changed. No files are staged,
no task result is certified, and independent pending work can resume.
Keep-work has no separate changed-path cap; normal inventory resource
bounds still apply. The read-only preview lists 50 paths per page by
default. `--page N` selects a page, and `--paths-per-page N` sets a one-off
page size from 1 through 1,000. All pages authorize the same complete
snapshot; neither option changes recovery scope.
`recover COMPONENT_DIR task TASK_ID` previews resetting one non-completed task
to pending, selecting its current unresolved attempt when required and safe.
Approval records the retry disposition without rolling back files, deleting
evidence, accepting execution, or starting work. A separate retained-run
blocker remains a separate recovery decision.
`recover COMPONENT_DIR task --all` is mutually exclusive with `TASK_ID`.
It previews all non-completed tasks, including those awaiting decisions, and
identifies pending no-ops. It never accepts a result or deletes decision or
attempt evidence. A selected explicit fence, ambiguous evidence, held lock,
or pending decision transaction prevents application. If interrupted after
the plan is saved, repeat the same approved command; if the interrupted
process left a stale operation lock, clear that lock first with `task unlock`.
Other task writers are fenced until the interrupted plan is reconciled.
The headless command reports a read-only preview until given exact approval.
Only a preview carries an approval and an `apply_command`. A task already
pending with no unresolved attempt reports JSON `result.state` as
`already_pending` and changes nothing.
Without `--approve` or `--json`, the interactive workspace offers confirmation
of the same plan in place. Declining makes no recovery changes.

`recover COMPONENT_DIR baseline` checks a new run's Git baseline. It offers
an index-only repair when the current tip is a recognizable queue-only
component acceptance, the checkpoint worktree equals `HEAD`, and the only
overlapping index entry is the queue's exact parent-commit version.
An exact `--approve SHA256` installs the queue entry from `HEAD`, leaving
other staging, files, history and task state unchanged. A clean baseline
reports `clean_baseline`; ambiguous changes or a retained run are refused
with guidance. Text, JSON and workspace confirmations use the same plan.

The TUI task header displays the executing component (not transcript focus),
the task ID and one-based position in `TODOS.yaml`, and completed/total and
integer percent complete. It also shows the number of tasks awaiting
decisions across the selected run scope. The header retains component progress during
checkpointing; it clears when the command exits. Embedded free-form `agent`
sessions remain separate from supervised `task run`.

For a locked Rust project, protected test and implementation execution records
the results of `cargo fmt --check`, `cargo clippy --offline --locked
--all-targets -- -D warnings`, `cargo build --offline --locked`, and
`cargo test --offline --locked`, in order, stopping at the first failure.
Missing Rustfmt or Clippy is a verification failure, not a skipped check.
Non-Rust verification keeps the existing approved language or test commands.

Protected task requests use Galla's 4096 process/thread allowance. When a
native Rust verification stage reports a process-limit interruption, Kvist
records it and retries that stage once in the same attempt, with one Cargo
job and one libtest thread, without calling the model. This setting stays in
effect for the rest of the attempt; the exact arguments, verification deadline
and grants are unchanged. It does not constrain worker pools or subprocesses
created by task code.
If verification still reports this limit, Kvist gives the model one separate
resource-recovery round with the command, limit and task-owned alternatives.
After model changes or a completed recovery report, the full pipeline runs
again. Later source repairs also receive the throttling context. A resource
interruption cannot count as a test result. If it persists after that recovery,
Kvist blocks the task and leads with the command, resource cause and corrective
action.

Security review tasks use fresh source-only context. Compliance tasks use
separate source-only observation and source-blind comparison requests, without
authoring tools. Host-written `IMPL.md` and item reports are observations, not
certification. An independent review may request human arbitration with
`decision_required: true` and a `decision` object containing `summary`, `why`,
`requirement` (an exact requirement locator from the selected review task),
`alternatives` (two to four distinct `{action, consequence}` pairs), and
`recommendation`. The recommendation explains which action to take and why.
Only one bounded, valid, redacted proposal from the final audit or final
comparison can pause the task. A missing or invalid proposal leaves the
review report advisory and records the rejection. Provisional proposals from
source-only compliance observations or evidence lookup responses
never pause the task or automatically carry forward to the final result.
Audits and comparisons receive a focused task brief. Initial review evidence
is capped at 8 KiB, independent of model capacity: source phases get a
task-prioritized path map and bounded prerequisite verification metadata;
comparisons get links to clauses and a bounded observed/test
summary. No initial request includes whole files or raw test output.
The host can fulfill up to two rounds of exact-path literal or line-range requests from
the current review snapshot, without giving the model tools or write
authority. The source-only compliance observer gets no task definition or
intent; the comparison never gets source or tests as files. The report
states gaps rather than certifying uninspected evidence.
An interrupted tool-free review with durably recorded cancellation returns
to pending and stops the run, retaining any completed source-only observation.
An explicit subsequent run can retry it; no review result is accepted.
Aim for 8,192 characters in a final independent review report; this is
guidance, not a completion condition. The hard limit is 65,536 UTF-8 bytes
per report, including after redaction. Advisory decision-support bounds
are unchanged. Blank or over-bound reports are
rejected, not clipped. A report rejected at this boundary is task-local
after durable reconciliation, provided evidence writes succeed and the
attempt was not interrupted.
All requests consume the same role task budget; configured limits are not raised.
Clean-slate review uses host review instructions, not configurable authoring
prompts or prior conversation. The selected model, reasoning policy and
approved resource/redaction limits still apply.

An ordinary blocked task does not prevent verification of an independent task
selected by continuous execution. Markdown status offers the continuous
command when it finds independent ready work in a component with task-only
blockers; real project, component and checkpoint fences still take precedence.

**Human attention briefs.** Review JSON has a same-stem `.md` companion containing
the agent-written report. Task decisions and blockers additionally name a
specific Markdown brief under `.kvist/attention/`, with task/attempt identity,
evidence references and actionable response instructions. Latest aliases are
replaced atomically; content-addressed historical briefs are not overwritten.
These are advisory presentation records, not approvals or new task authority.
They are operational evidence outside automatic checkpoint ownership, like logs;
review companions remain inside existing review checkpoint ownership.
Agent explanations cover the issue, design impact, alternatives/tradeoffs,
recommendation/rationale and uncertainty. If a failed provider cannot explain,
the host labels its observed-error summary rather than calling that provider
again or fabricating an agent recommendation.

### Deterministic decisions

`decision COMPONENT_DIR` lists paused decision/blocker tasks or shows the sole
open one. The explicit component remains visibly prefilled in the shell.
Command-named components use an explicit relative path (for example `./plan`);
prefill and printed instructions disambiguate it. Task-option completion uses
the explicit component, not a different selected shell component.
Subcommands follow the component:

- `actions`: list numbered, host-authenticated response commands, including
  existing retained plans, without inference.
- `do NUMBER`: invoke exactly that displayed response without copying hashes.
  A choice prepares a plan, while apply-only and apply-and-continue have separate
  numbers and explicitly acknowledge the frozen review/exception. The full
  expansion is printed before execution on stderr. There is no extra prompt.
  Numbers are component-scoped, monotonically allocated and never reassigned
  within retained state. Unknown/tampered/stale actions fail without guessing.
  Tab completion shows numbers with descriptions for the explicit component.
  Full option expansions include `plan --catalog SHA256` (requires `--option`)
  to pin the catalog's exact bytes; invoking the expansion and its number
  enforce identical choice freshness. Numbers do not change this command's
  arguments or supply undisclosed authorizing state.
  State is an authenticated version-1 native JSON registry at
  `.kvist/decisions/shortcuts.json`; its Rust/Serde authority is
  `src/task_commands/decisions/engine/shortcuts.rs`. This is a convenience
  reference to canonical evidence, not a new approval or shell-execution grant.
  Retain the registry: deleting/restoring shortcut state is not supported as a
  way to keep old numeric references valid. Listings contain historical actions;
  freshness is checked on invocation. Repeating a continuing response is an
  explicit ordinary-run request, not an exactly-once continuation promise.
  The registry retains at most 2,048 actions and 1 MiB of JSON; there is no
  pruning command. Limit failures leave existing numbers intact and name the
  full-command fallback.

- `show [TASK_ID]`: inspect retained evidence, available options and discussion.
- `options [--task TASK_ID]`: ask a tool-free architect to propose 1-32
  stable named options, separating substantive choices from interaction actions.
- `discuss MESSAGE [--task TASK_ID]`: append a bounded decision-scoped question
  and agent answer without changing intent, grants, approval or task state.
- `plan [--task TASK_ID] [--option OPTION_ID] [--guidance TEXT]
[--import PATH] [--review-exception TEXT]`: prepare an agent-assisted or manual
  typed plan, validate it and display the complete changes plus approval token.
- `apply PLAN_ID --approve SHA256 [--continue]`: apply the frozen, authenticated
  plan without inference, acknowledge its review or explicit exception, record
  accepted intent revisions and decision disposition, then optionally resume
  normal component execution.

Inspection and manual plan preparation require no model; advisory review of a
manual draft still runs unless explicitly excepted. Agent operations start
with the current question or objective and a map of relevant snapshot paths,
not artifact bodies. The model may request up to two batches of three literal
or line-range excerpts from scoped local intent, the selected task and queue,
retained evidence and discussion, and the root and immediate parent contracts.
Peer implementations and independent review conversations stay out of scope.
Inputs/options/plans/reports live under
`.kvist/decisions/` as versioned JSON plus Markdown. No choice is scraped from
Markdown. Choosing prepares work; only exact plan approval authorizes changes.
Fresh planner output contains complete changed local intent documents and typed
task additions/updates/retirements, never queue lifecycle/acceptance metadata.
Manual input uses the same schema and validator, not a whole replacement queue.
No source or arbitrary filesystem writes are allowed by decision application.

Plans have per-input-file 1 MiB and aggregate 8 MiB bounds, with up to 4 MiB
for retained transaction JSON containing both before and after snapshots.
Model frames have a 32 KiB initial metadata limit and are additionally bounded
by configured context/output budgets. Each excerpt is limited to 40 lines and
2 KiB of escaped text, with limits or unavailable evidence surfaced explicitly.
Discussion history is retained, not pushed into the model frame or silently
truncated. A discussion has at most 32 exchanges and 256 KiB; a model
support report has at most 65,536 bytes, including after redaction. Input, source, approval or evidence drift refuses application.
Configured serving context limits are enforced. Without one, local frame and
excerpt limits still apply and the provider can refuse the request.
Pending checkpoints and unresolved attempts remain protected. A persisted
decision transaction fences all ordinary task/acceptance/repair writers until
the identical approved apply finishes. Partial writes retain before/after bytes
and progress; reapplying the exact plan recognizes its own writes, never calls
the model again, and never overwrites external edits.
The accepted change-set is distinct from final implementation acceptance and
from a Git commit. No push or automatic Git publication occurs.

Resolve plans reopen only the selected known paused task and wire newly added
prerequisites ahead of it. Rejection/new direction is custom guidance, not fake
completion. Withdraw plans explicitly retire the selected uncompleted tasks and
every affected uncompleted dependant into the decision record with rationale;
completed/live/fenced tasks and their evidence cannot be withdrawn. Discarding
existing source or removing a guarantee requires a separately approved change.
Manual edits remain possible, but invalidate staged approval and require
regeneration/import. Repair remains recovery, not a product-change back door.
Until transcript rendering is integrated, printed Markdown files remain usable.

The manual/model draft is native strict JSON version 1, defined by `Draft`,
`DocumentEdit`, `TaskDefinition`, `TaskEdit`, and `Disposition` in
`src/task_commands/decisions/types.rs` (Rust/Serde parser authority, not a claimed
external JSON Schema dialect). A minimal unchanged-intent retry is:

```json
{
  "schema_version": 1,
  "rationale": "The human repaired the environment; retry with guarantees unchanged.",
  "documents": {},
  "tasks": [],
  "disposition": "resolve"
}
```

`documents` maps only `REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md` to complete
changed text; omit unchanged entries. Optional `document_edits` is an ordered
array of `{ "path": "DESIGN.md", "before": "unique exact excerpt", "after":
"replacement" }`, with at most 128 edits. Each nonempty anchor must match
exactly once; no fuzzy matching, regex or shell is used. The same path cannot
also appear in `documents`. These bounded edits keep large unchanged files out
of model output; the host materializes, validates and previews complete files.
`tasks` contains tagged `action` edits:
`add`/`update` have a complete `task` object with `id`, `title`, `description`,
`context`, `purpose`, `expected_outcome`, native `kind`, `depends_on`, and
`requirements`; `retire` has `id` and `reason`. Unknown fields, whole queues,
timestamps, statuses and acceptance IDs are rejected.
`regression_tests` is optional on authoring definitions; omission preserves
prior selectors on update. An explicit empty list removes them.
The disposition is `resolve` or `withdraw`. Host-authored lifecycle/revision metadata and retained
retirement records are visible in the frozen plan preview before approval.
`--continue` is a separate opt-in to ordinary execution after application,
requiring its independent existing execution approval; it never broadens the
intent plan's filesystem authority.
Nonstreamed execution progress is diagnostic stderr; final results remain stdout,
so `--json decision ... apply ... --continue` retains one valid JSON result.

## Planning new work

`kvist task plan COMPONENT --idea TEXT` drafts work with the architect model.
`kvist task plan COMPONENT --import FILE [--review-exception REASON]` takes
the same strict native version-1 JSON without a drafting model. An advisory
model reviews the materialized candidate unless an explicit reason is supplied.
The plan is provisional until the operator uses the displayed numbered
response (`kvist decision COMPONENT do NUMBER`) or
`kvist task apply COMPONENT PLAN_ID --approve SHA256`. Approval schedules work
but does not run it, change existing task dispositions, certify it, or commit it.

`QueueDraft` and `WorkItem` in `src/task_commands/decisions/planning.rs` define
the native Rust/Serde JSON format. A work item supplies a unique kebab-case
stem, title, context, purpose, requirement references, optional prerequisite
task IDs, and a description and expected evidence for each lifecycle phase.
Rust work items supply `regression_tests`, up to 16 exact, unique libtest
case names, for the `contract_tests` phase. The approved Cargo pipeline must
observe each named case passing; unrelated failures also block completion.
The host adds `implement-code`, `contract-tests`, `source-review`, `security-audit`, and
`compliance-review` in that order, ties each phase to its predecessor, and owns
all lifecycle metadata. Implementation includes white-box tests. Contract
tests are authored independently under `tests/<project-relative component path>/`.
Each component owns only the immediate files at that path. Subdirectories
mirror descendant component paths. The external lane requires a container
project root, not a component or Cargo package with its own local `tests/`.
Optional `document_edits` use the existing
exact excerpt format for local intent. New locators resolve only in local
requirements/contract/design, the root contract, or the immediate parent
contract; at least one local requirement reference is required. Planning is
for additions; changes to paused work continue through `decision plan`.

## Protected resilience

Tool-batch budget feedback reports the estimated input, output reserve and
context bound before dispatch. The model can narrow the batch or reissue one
that fits after a bounded fresh-context handoff; old calls are never replayed.
A numbered `read_file` page shortened for a model request reports the complete
lines actually delivered and the next line, independently of the full retained
observation. `TASK_BRIEF.json` resolved requirement locators identify both the
authored reference and the exact `read_file` path and one-based line.
A context deferral leaves the task pending and skips it for the current pass.
Use `report_result` alone with a nonempty summary and evidence entries
(`path`, `observation`). Each entry must name a file changed by a confirmed
authoring effect in the current run. Reads and unchanged writes do not
qualify. Independent audits and reviews stay tool-free; Kvist persists their
timestamped reports before recording an outcome. The report enters the existing host verification
path, not an automatic completion or acceptance path. When an initial
authoring task declares named regressions, a tool-free summary can reach
verification only after a confirmed net file change. Tasks without named
regressions retain their existing tool-free verification path.
Call `request_information` alone with three nonblank single-line UTF-8
strings: `need` (a specific fact, artifact or broker-readable location;
512 bytes), `checked` (what was already checked; 1024 bytes), and `unblocks`
(the next action it enables; 512 bytes). No other fields are accepted.
Kvist records the redacted request and reconciles the task to `blocked`
without running verification, changing intent, or rolling back earlier work.
No sibling calls execute, including on invalid submissions. In continuous
execution independent work remains eligible. Supply the answer in approved
guidance or make the artifact available within the existing broker scope,
then transition the task to `pending` and retry. A choice requiring new
authority uses `propose_decision`; a specific package uses `request_dependency`.

Authoring task definitions can declare up to eight
sorted, unique `required_read_paths` (component-relative `read_file` paths,
each at most 256 bytes; use `tests/<file>` for a flat contract suite). The
task brief lists these inputs. Kvist checks them through the same broker
before inference. This is a readability check, not a content attestation or
authority grant. A missing input blocks that task rather than starting a model.

After two refocus-driven fresh contexts without a confirmed edit or new
operator guidance, the next refocus trigger blocks only that task. Refocus
handoffs name recent file reads without restoring old tool calls or results
and prompt for a concrete step, focused inspection or information request.
The stop records observed inspections and changes; it does not guess the cause.
An exhausted transient model outage defers only the affected task when its
effect state is reconciled. A rejected proposal or unsubstantiated blocker
first receives bounded same-attempt correction, not an immediate run stop.
A verified process-limit termination or observed nested-test failure may
isolate a failed repair; an ambiguous runner exit cannot.

Protected resilience retains the selected model, approved grant and original
task. Detection uses bounded deterministic heuristics, not semantic
certification.
Protected streaming uses Sav's `StreamLoopDetector` and transport
`RepetitiveGeneration` report. Repetitive generation has two autonomous
corrections across authoring and repair, with no reset on guidance, progress or
compaction. The first correction steers in context; the second starts a fresh
conversation for the same attempt and carries forward the original task and
latest operator guidance, not prior tool results. Generation
recovery discards incomplete proposals and cancels only the model operation.
Repetition after the fresh-context correction may terminate as stalled, never
as completion or a human decision.
Repeated tool proposals, observations, failures and cycles instead receive
in-run steering without a correction-count cutoff. The host records why it
intervened and what the model should do next, shows periodic progress notices,
and uses the existing approved bounds. It preserves completed effects and
pairs any withheld calls with not-executed results. Recurrence alone does not
become a request for human input. Novel read-only inspection has no turn cap.
Read suppression requires the same observed content revision; a covered range
alone cannot hide changed bytes. Failed inspections/edits are failed results,
not successful process observations.
In a validated model turn, malformed `read_file` or `list_files` arguments
are failed tool results, not permission denials. Kvist allows two corrections
in the same attempt, shared across authoring and repair with no budget reset.
It withholds same-batch writes, dependency acquisition and decisions. A third malformed batch blocks
the task without replay; independent ready work continues after durable
reconciliation. Scope violations and unknown tools remain fail-closed.
To report a blocker for the current task, a tool-free final answer starts with
`KVIST_TASK_BLOCKED:` followed by the reason. This blocks authoring rather than
entering verification and is not a request for a human decision. Elsewhere,
report prose is advisory and does not determine the lifecycle. Alternatives in
summary, rationale or patch retain human
arbitration; an internal-note phrase cannot override that classification.
These conservative report checks do not certify semantic task completion.

Verification repair retains both verification and repair evidence. Repair
errors propagate, cancellation stops scheduling, and decisions use the same
awaiting-decision disposition as initial authoring. Source/test digest failures
are fatal evidence failures. Initial authoring and all repairs share the
approved role's model wall/token accounting rather than fresh per-repair
allowances. Verification retains its separately approved enforcement limits
and does not debit the model token allowance; elapsed sequence time still
consumes the aggregate deadline. There are at most four ordinary source repair
rounds, separate from process-limit recovery.
Only a known completed verification failure is automatically repairable;
unknown effects, cancellation, timeout and output overflow fence recovery.

If a failed protected Rust test stage reports Galla's no-nesting diagnostic,
Kvist gives the model one focused environment recovery round, separate from
ordinary source repair. It re-runs the approved verifier after that round; a
repeated refusal surfaces the current command, host-lane prerequisite and
retained evidence before older history. Output is only a diagnostic hint,
never proof that host-native assertions ran or an acceptable red result.
Recovery may fix portable assertions or place native assertions in an
established, mandatory host lane when the approved scope allows it. Dropping
native coverage, adding an uncontrolled skip, or changing an approved
named regression's expected result is not a correction. A protected green
establishes only the result of its approved checks, not host-lane coverage.
Protected authoring has no host-test or shell tool, and a host-lane result
does not substitute for protected verification or human disposition.

Neither a repair invocation nor guidance resets sequence stall protection.
All model attempts share monotonic known usage and conservative unknown
reservations. Known usage above a
reservation increases debit; unknown attempts never refund or restore
availability. Sequence diagnostics identify elapsed time, model charges and
remaining approved allowance without treating verification as model tokens.
Repeated identical verification diagnostics without a changed source/test
revision stop repair with a focused blocker and reconciliation guidance.
Changed revisions permit useful reverification but do not replenish generation
corrections.
Required final change-detail collection preserves its existing local inventory
scope, applies bounded deterministic inspection, and fails explicitly on
observation errors rather than silently recording partial successful evidence.
Final collection/evidence and canonical completion recheck original sequence
interruption; filesystem operations remain cooperative, not an atomic snapshot.
All repair outcomes, retained decisions, unknown effects and digest failures
retain their original task disposition; no limit broadening or automatic
effectful external-agent restart is implied.

Protected inference calls use automatic transient retries: the selected native
profile's `max_attempts` (1-32, default 3), exponential
backoff capped by `retry_max_delay_secs`, and jitter between half and all of
each scheduled delay. Explicit command-endpoint profiles use three attempts
with 2-second base and 30-second cap. All waits and requests consume the same
approved role wall budget; token reservations remain cumulative. Retry notices
are redacted, emitted on stderr without requiring logging configuration, and
recorded in the live journal. Exhaustion names phase, model, endpoint, attempts,
elapsed time and stopping bound. HTTP 429/500/502/503/504/507, transient socket
errors and transport watchdogs are retryable even after provisional stream
progress: a notice and diagnostic event explicitly discard the incomplete
response, whose proposals were never executable. No retry replays effects,
verification, or an entire task.

Explicit task execution/verification failures return nonzero. A blocked task
retains the cause and reports the attempt, log and explicit retry command.
Continuous execution uses the scoped reporting rules above. A failure to
persist that disposition instead reports the unresolved attempt and retains
its fence. Separate attempts retain distinct evidence even when started within
one clock second. `task next` and automatic selection refuse unresolved attempts.
Continuous runs leave decision-blocked tasks unfinished while independent
work proceeds, and stop on unresolved evidence. Diagnostic EOF or a different
next-ready task is never evidence of completion.

`task finalize COMPONENT TASK ATTEMPT block --reason TEXT` can explicitly
abandon the latest task attempt even while valid intent is stale or another
task is blocked. It preserves evidence and filesystem effects; it does not
accept intent, certify completion/no execution, or roll back changes.
Result-digest drift and changed execution approval do not prevent rejection.
Malformed artifacts, operation locks and explicit recovery fences still
refuse it. A repeated identical block decision can finish interrupted
recording, but an older attempt cannot dispose a newer one. `--commit` is
invalid for a block disposition. Task-log inspection permits stale intent.
For stale intent plus an unresolved attempt, inspect and block the attempt
first; then review `component accept COMPONENT`, and only afterward use
`task transition COMPONENT TASK pending`. Acceptance remains fenced until
the abandonment is durable and never labels blocked task state current.
`finalize ... accept`, ordinary transitions and task execution keep their
existing current-intent requirements.

`task unlock` and authenticated `task recover ... execution-did-not-start`
also permit otherwise valid tracked stale or blocked components. Unlock
removes only a provably stale operation lock; a live owner remains protected,
and unresolved attempts still fence later writers. No-launch recovery retains
its exact authenticated policy, scope and queue checks and restores only the
recorded pre-attempt state. Neither command accepts changed intent. Review
and `component accept` remain necessary before ordinary work on stale intent.

All ten legal edges among the five task states are command-level operations;
the other fifteen edges, including self-transitions and moves out of completed,
are refused without changing queue or evidence. Entering blocked or
awaiting-decision requires a nonblank reason; other targets forbid `--reason`.
Entering in-progress requires the complete dependency chain, including when
resuming awaiting-decision. Leaving a pause clears its reason.
Both finalization dispositions require the latest exact task/attempt with
matching schema/task identity and refuse conflicting dispositions or recovery
decisions. Acceptance writes the completed queue decision before appending
the final event and refuses another task's unresolved attempt or recovery
fence, just as ordinary queue writers do. Repeating the same
`finalize ... accept` without `--commit` finishes missing recording or returns
the existing decision without another event or queue rewrite. Already accepted
work is not recommitted by repeating finalization; use the reported acceptance's
`component commit` recovery.

`component commit` retries or performs the
isolated index commit for an already accepted set (the acceptance id is
reported when `component accept --commit` records the acceptance but cannot
create the Git commit).

**Guidance.** Project-state domain failures end with a `hint:` line naming the
concrete unblocking command. A non-current project state is never shown bare:
`status` (all three formats) lists every non-valid root artifact with its
exact reason, plus the project-root diagnostic and discovery error when
present, and a concrete action per state — `kvist init` for uninitialized,
`repair --reset PATH` for partial artifacts, ordinary `repair` for set lists,
and proposed `repair --salvage`, reset or clean slate for other invalidity.
Unsupported versions offer a supporting binary or approved reset, not migration.
`status` (overview and text)
renders, per component, state, document validity, task progress, the next
ready task, an Action line for every non-current state, and — for stale
components — each changed document with its expected and observed revision
plus a `git diff HEAD -- <path>` review hint; those per-document lines carry
the same left border as the rest of the report, aligned under the changed
document's name. For blocked components, the status output lists
each blocked task with its `blocked_reason` first line in full (soft-wrapped
to the display width, never truncated) and the exact
next command (`task transition <COMPONENT_DIR> <TASK_ID> pending`, after
resolving the recorded blocker, with an incomplete-dependency count when
applicable); this reopens the task but does not execute it. Awaiting-decision tasks are listed with
a pointer to the task-states help topic. The shell's `tasks` table carries the
same per-task reason and next-command details. Every Action line names a concrete
next command or the `kvist help <TOPIC>` that explains a required human
decision. Invalid `task transition` failures report the legal transitions from
the current state plus a pointer to `kvist help task-states`.

`status --unfinished` hides a current component only if its valid task queue
has no incomplete tasks. For dependency-ready work `status` distinguishes
intent state from continuous-run checkpoint blockers. A dirty initial scope
lists repository-relative paths and whether each differs in the index or
worktree, then directs the operator to review and commit intended changes or
set drafts aside explicitly. A retained definition mismatch names the ledger
and known active item; it directs the operator to inspect retained evidence,
not commit or discard the ledger. A retained mismatch may be shown alongside
stale intent; a fresh-baseline check is only relevant for runnable intent.
These are read-only observations, not a
preflight authorization. Native text and JSON may add a `checkpoint` report
without changing the version-one envelope.
Gating success messages chain to the next lifecycle stage (`component accept`
points at `task next`; `task run` points at `task log`; `task approve-policy`
points at `task run`). Agent configuration commands operate on the project
configuration inside a project and on the global user configuration outside one
(as if `--global` were passed).

`repair` leaves valid queues exact and automatically normalizes invalid set
lists and dependency declaration order when strict validation of the candidate
succeeds. Comprehensive salvage planning is enabled by default; `--salvage`
explicitly requests that same default. Salvage proposes reconciliation and removal of
unrecoverable tasks and affected dependants. It preserves valid task identities,
statuses and dependency edges rather than inventing successful verification.
Missing timestamp objects/fields are repaired automatically with a backup and
without approval. Task status, authored fields, blockers, dependency edges,
finalization references and component revision/revalidation metadata are
preserved. Existing dates remain exact. Missing creation uses the earlier of
the epoch and available date bounds; missing update uses creation as a synthetic
lower bound. Missing completion stays null, even for an already-completed task.
`timestamps.recovered: true` identifies this unavailable history. Native
validation allows completed tasks with null completion only with that flag;
supplied dates retain ordinary calendar and ordering validation. This optional
boolean defaults to false and is omitted when false. True permanently
identifies unavailable original timestamp history; synthetic values are not
observed dates. Malformed supplied history still proposes an approved blocked
recovery record rather than silently replacing data. Future explicit
task transitions record their real update/completion times without clearing this
provenance. Original claimed status and the unknown-history explanation are shown
in any destructive proposal and blocker; originals remain in the backup.
`--reset PATH` (repeatable, project-relative) proposes replacement of a named
root/component artifact with its native draft template; `--clean-slate` proposes
all root/component templates plus archiving project-owned `.kvist` and
`.kvist-attempts` workflow directories. Source and VCS files are never reset.
Unknown versions require explicit reset, not migration. Reset queue revisions
are deliberately unaccepted. Existing execution effects remain unknown.

For invalid Markdown, default salvage proposes native markers/headings and
canonical required sections while preserving prose and unknown sections.
Missing/empty sections and reset drafts receive visible recovery-draft prose and
`<!-- kvist-recovery-blocker: REASON -->` on its own line outside code fences.
These documents pass structural validation but report blocked readiness.
Acceptance and task execution refuse unresolved local intent/record blockers,
immediate-parent contract blockers and global project-intent blockers. Removing
all active markers after resolving their content removes this specific gate;
ordinary revision acceptance is still required. Marker examples inside fenced
code are inert. Subordinate headings remain inside their required section, and
fenced example headings cannot satisfy required sections. Known unsupported
versions are not relabeled. Fenced text is retained during structural salvage.

Salvage/reset/clean-slate are proposals until `--approve SHA256` matches the
displayed plan token. The token binds the canonical project location, exact
original object digests, proposed replacements, reasons and archive scope.
No destructive proposed operation is applied without approval; `--dry-run` never writes,
even with approval. Rerun the same options with the token to apply. Input changes
invalidate it. Resetting a queue with retained execution evidence requires
clean slate, not an ordinary reset that would orphan that evidence.

Every application creates a private `.kvist-recovery/` backup bundle containing
original bytes/objects and a JSON manifest with before/after digests and progress.
The backup path is reported, including on partial failure. Original permissions
are retained in the backup; newly written artifacts are private. Backups are
excluded from component discovery. Recovery does not require configuration or
queue validity; traversal and resource failures are explicit. Live task locks
block writes, and ordinary repair does not bypass unresolved attempts.
The command exits nonzero while any structural artifact problem, discovery
failure or unapplied proposal remains. JSON retains `state_before`, `state_after`,
`queues`, `remaining` and adds `plan`, `approval`, and `backup`. Structural
validity does not assert readiness, acceptance, environmental health or compliance.
`blockers` reports structurally valid recovery drafts separately from `remaining`;
structural recovery can succeed while documents/tasks remain blocked.
Component-validation JSON keeps structural `valid` separate from readiness
`blocked` and `blockers`; status components also expose `recovery_blockers` paths.

`repair --ai PROFILE --proposal PATH` optionally stages a new, private JSON
proposal using a native profile from the shared project/user registry, independent
of `kvist.toml`. PATH must be outside managed artifacts and workflow/VCS storage,
with real existing directory parents; an existing file is never overwritten.
Only deterministic failures or data-discarding salvage qualify. Each target
starts with a path map, not file bodies. The model may request up to two
batches of three bounded excerpts from the target, local intent, nearest
parent contract and root contract. No peer internals, execution tools or live
filesystem access are available. There are
at most eight targets, 64 KiB per target, 256 KiB per context, 256 KiB per response,
8192 output tokens and a shared 120-second inference deadline. Configured context
capacity is honored; absent capacity uses an explicit provisional 32768-token
bound, not a discovery prerequisite. Invalid/unsupported or oversized inputs and
invalid responses fail without managed writes. AI does not edit execution evidence
or change queue schema.

`repair --proposal PATH` validates and previews that frozen proposal;
`repair --proposal PATH --approve SHA256` applies it without inference, using
ordinary exact-input approval, evidence guards and verified backups. Source,
context or proposal changes invalidate approval. AI Markdown remains blocked;
AI queue tasks are blocked with unknown-history provenance and stale revisions,
never fabricated completion. `--ai` cannot accompany approval, dry-run, reset or
clean slate; `--proposal` cannot accompany reset or clean slate. Staging is the
only explicitly requested unapproved write and never overwrites an existing file.
On failure, deterministic reset/clean slate remain the backed-up fallback.
Inventory respects project `.gitignore` directory exclusions so ignored scratch
worktrees are not implicitly repaired. The ignore policy also binds approval.
Explicitly configured/selected component roots remain inspectable even beneath
an ignored namespace.
`--backup-dir PATH` selects alternative private storage when the default is
unusable; it is included in the approval binding. Within the project, custom
storage must be root-level `.kvist-recovery` or `.kvist-recovery-NAME` so backups
cannot masquerade as components. Intact object quarantine requires same-filesystem
storage; regular-file backups may use other filesystems.
When resetting `kvist.toml` (explicitly or by clean slate), `--component-root PATH`
chooses the replacement component tree without editing TOML. It is a bounded,
non-traversing project-relative path, defaults to `.`, and cannot select VCS,
build, attempt or recovery storage.
External backup storage must be outside every object being quarantined.

`vendor` is an explicit operator-authorized provisioning step (ADR-0020, ADR-0013): it
detects the project's language strategy and performs that language's
host-authorized provisioning pass from the exact locked versions, then enforces
readiness, failing closed when the lockfile drifted or locked material is
missing. Rust defaults to selected native Cargo data and a small lock-bound
`.kvist/cargo-cache.json` receipt. Configured fetch/admission runs only in the
closed Galla sandbox; portable directory export is explicit and separate.
Other supported languages provision their native offline resources
(Go's native module cache via `go mod download`; the JavaScript package
cache via `npm ci`/`yarn install --frozen-lockfile`; the Python locked wheels
and provisioned virtualenv; the C/C++ project-local Conan home and generated
build files via `conan install --build=missing`).

`toolchain` is a host-authorized provisioning step (ADR-0012): it
resolves the project's pinned Rust toolchain (`rust-toolchain.toml` or
`rust-toolchain` at the project root, else the rustup default), installs the
pinned channel via `rustup` when absent (the supported upgrade/downgrade
path), validates the toolchain layout, and records the versioned toolchain
manifest under `.kvist/`. It is the only supported toolchain change path and
never runs inside a sandbox. Builds and verification never install, upgrade,
or modify a toolchain; they consume the provisioned one and fail closed when
it is absent or has drifted from the recorded manifest.

Acquisition and offline verification stage their runtime shims in private
per-operation directories outside the project. Those directories survive the
runner invocation and are then cleaned up, including on failure. They do not
leave runtime symlinks under `.kvist` or exempt project state from writable-scope
validation.

Commands are non-interactive unless their contract explicitly obtains terminal
input; `prompt` (with a terminal), `shell`, the agent setup/configuration flows,
are the interactive exceptions. `prompt` obtains a terminal to open the standalone
`skott` shell; with no interactive terminal it runs the same shell
headless (`skott --headless --json`), which is sandbox-only and rejects
`--allow-host-execution`.
Success is written to standard output. Domain failures are actionable, written
to standard error, and return a nonzero status. Parser help returns success and
parser input errors use the parser's nonzero status.

`prompt` runs the standalone `skott` shell in every case: on an
interactive terminal the shell is interactive (sandboxed and multi-turn by
default, with an interactive `--allow-host-execution` opt-out); without a
terminal it runs headless, inheriting the child's standard output. Global
`--json` selects the headless NDJSON event stream, which ends with a
run-summary disposition; plain mode inherits the child's answer text.
`--allow-host-execution` is rejected for headless execution. Model selection
is limited to the configured models for the selected role. Reasoning effort
is a typed per-invocation value and is passed through to the shell.

`agent setup` always runs the generated provider command with the fixed prompt
`Reply with exactly: OK` before role configuration is persisted. The explicit
setup invocation first presents the runtime's bounded provider model catalog
when available and places manual entry behind a final custom choice. It
acknowledges current host authority for those discovery commands and the
qualification command only; it does not authorize a later `prompt`.
Kvist does not parse or reinterpret provider catalog descriptors; it receives
the runtime's validated rendered profile and stores that exact selected command
for the requested roles.
Qualification failure returns without persisting the new model. `--force`
still runs qualification but permits a non-cancellation failure to be persisted
after a visible warning; setup never offers an interactive save-after-failure
bypass.
With global `--json`, setup writes its interactive transcript and status to
standard error, suppresses qualification-command output, and writes exactly one
result object to standard output.
A setup invocation that binds an already saved reusable runtime profile does
not generate or execute a new qualification command.

`agent check` live-verifies the model profiles configured in the selected
scope (the project-local `kvist.toml` by default, the user configuration with
`--global`). It lists the profiles and obtains an explicit interactive
acknowledgement before executing any profile command; that acknowledgement is
also a cancellation point. A refusal, cancellation input, exhausted standard
input, or interruption ends the check without executing a test command and
without changing configuration. Each profile is tested on the host with the
runtime's bounded verification and the fixed prompt `Reply with exactly: OK`.
For each failing profile, the check offers removal (the standard profile
removal semantics, including role-binding clearance) or ignore for now
(configuration unchanged), and it remains cancellable at every prompt. With
global `--json`, the transcript goes to standard error and standard output
carries exactly one result object, as in the other interactive agent flows.
`agent role list` presents only the predefined roles (developer, architect,
security-reviewer) and their assigned model profiles, and never presents model
profile names as roles.

`init` writes the complete root artifact set only for an uninitialized project,
is a no-op for a current project, converts an existing Rust package into draft
`.kvist/` metadata, and refuses every other state.

`component new` creates all three intent templates after checking every
destination and never overwrites. `component validate` validates all three
documents. `component accept` validates local intent and the immediate parent
contract, records their exact revisions in the queue, and clears attributable
stale evidence without changing task definitions or status.

The pre-spawn dogfooding recovery surface provides explicit attempt recovery
only when authenticated evidence proves the runner descriptor was not launched
and no write scope was exposed. `task finalize` records an explicit human
disposition for a completed attempt and optionally creates the acceptance
commit. Acceptance operations support an explicit `--commit` option, and
`vcs commit-accepted ACCEPTANCE_ID` retries a commit for an already accepted
set.

`shell [PROJECT_DIR]` starts the interactive workspace shell and requires an
interactive standard input; it fails with an actionable diagnostic otherwise
and is not supported under global `--json`. Lines are parsed against the same
command surface as the CLI. Static completion is derived from that surface (including the help topics as
closed value sets for `help [TOPIC]`) and dynamic completion covers component
paths, task IDs, attempt IDs, model profile names, and the active VCS branch; dynamic sets are refreshed after
every executed command and each source degrades independently without aborting
the session. The shell builtins are `cd [COMPONENT_DIR]`,
`tasks [COMPONENT_DIR] [--status STATUS] [--all]`, `run [COMPONENT_DIR
[TASK_ID|N]]`, `help [TOPIC]`, `last [COUNT]`, `history [COUNT]`, `journal`,
`locks [clean]`, `theme [set <NAME|PATH>]`, and `exit`/`quit`. `tasks` lists
only ready (schedulable) tasks by default, numbered in queue order so row 1 is
the next task, with the full count always shown; `--all` (or an explicit
`--status`) lists every task with its state. `run N` executes the Nth ready
task; an exact task ID always wins over a number. `help` with no topic lists the builtins and the
available help topics; with a topic it renders that topic, exactly as
`kvist help [TOPIC]` does. The `tasks` table lists each blocked and
awaiting-decision task with its truncated reason first line and the exact next
command (the same run/transition logic as the status report), so no non-current
task is shown without the step that resolves it. `cd COMPONENT` remembers a
default component for the builtins and for
completion ordering; when `tasks` or `run` names a component different from the
current focus, the shell prints a hint to switch and leaves the focus
unchanged. Bare `cd` (or `cd -`) clears focus and returns to project scope.
`cd` never prefills a destination. `status` visibly prefills the selected
component even when entered without trailing whitespace; deletion remains
effective, and `--details` expands only the chosen scope.
`run` without a task ID starts continuous work without confirmation. If no
component remains in the input, it runs across the project. `prompt TASK_ID` opens the external
editor seeded with
the task context and submits only after explicit confirmation. `theme`
previews every available theme (the current one first, then built-ins and
user specs) as a live box drawn in the theme itself, and `theme set
<NAME|PATH>` resolves a built-in name (`dark`, `light`), a registered
user-theme name, or a spec file path, applies the theme to the session
immediately, and persists the preference to `.kvist/theme` with an atomic
write; a preference that cannot be resolved is reported and leaves the
session theme unchanged.

Shell presentation degrades to plain text when `NO_COLOR` is set (any value),
`CLICOLOR=0`, `TERM=dumb`, or stdout is not a terminal; `CLICOLOR_FORCE` (any
value but `0`) forces styling even when stdout is not a terminal. Styled
rendering is driven by a semantic palette of named roles (prompt, component,
failure, indicator, border, dim, the six status hues, and the agent result
surface) resolved once per session: the `dark` theme (default) and the
`light` theme are built in, and a user theme is a TOML spec at
`~/.config/kvist/theme.toml` (or `XDG_CONFIG_HOME/kvist/theme.toml`) with a
`name`, an optional `mode` (`dark` or `light`), and a `[colors]` table
overriding any palette role with a `#rgb`/`#rrggbb` hex, a named ANSI color,
or a 0-255 index. Resolution prefers, in order, the `KVIST_THEME`
environment variable, the project-local `.kvist/theme` preference, the user
preference at `~/.config/kvist/theme`, an OSC 11 terminal-background probe
(light when the probed surface is light), and the `dark` default; an
unresolvable preference reports a warning and falls back to detection. The
`dark` theme renders the agent result surface on a deep near-black RGB background;
`light` uses clear white with independently contrasting accents. Raised panel
background and selection foreground/background are additional semantic roles,
shared by the full-screen host and Blad.
Styled rendering keeps table columns aligned on visible width. When stdout is a
terminal with a known width, the shell soft-wraps output at word boundaries so
no line overflows: titled boxes (welcome banner, streaming stages, the
`Prompt` stage) wrap their rows to the box's inner width — at least 40
columns, never wider than the terminal width minus a margin or 100 columns,
whichever is smaller — and the border is drawn on every physical line; bordered
status-report lines (`│…│`) wrap their inner content with the border and
padding re-drawn per line; plain lines wrap with each continuation line
prefixed by the line's leading whitespace so text blocks keep their
indentation, and a `key: value` line wraps with its continuation lines
aligned under the start of the value. Wrapping is a presentation-only
transformation: piped, captured, or width-unknown output is byte-identical to
the unwrapped form. Output is paged
only when it would scroll past the terminal height
minus the prompt row (a 15-line fallback when the height is unknown), and
`KVIST_NO_PAGER` disables paging; paging runs the built-in full-screen pager
with a one-column right-hand scrollbar whose proportional thumb shows the
output's size and the current position (keys: `q`/`Esc` quit, arrows/
`j`/`k` one line, `PageUp`/`PageDown` a page, `g`/`G` the ends, `d`/`u` a
half page, mouse wheel), and a pager that cannot take the terminal falls
back to direct printing. The prompt draws a single full-width separator rule
above the status line, with the most important key hints as dim ghost text
on the input line (whole hint groups dropped from the tail so they never
truncate, and sized to end before the status badge so the badge on the input
line's right edge is never hidden by them). The prompt
reports the last command's exit
state with a failure marker until a command succeeds; Ctrl+L clears the screen
and redraws the prompt. Completion describes dynamic values (task status and
title, a next-ready marker in run contexts, the current component), and a
complete `--` token ends flag parsing and switches to positional completion.

The shell persists an append-only JSONL session journal at
`.kvist/session.log` and a line-based editor history at `.kvist/history`; both
are local uninspected state and MUST NOT be treated as compliance evidence.
Command failures, prompt-editor cancellations, and transient terminal read
failures do not terminate the session; repeated terminal read failures exit
with an actionable diagnostic. SIGINT during a running command requests
cancellation, terminates the supervised process group, and returns to the
prompt with durable task state left for explicit finalize or recovery.
Streaming task execution relays sandbox output to the terminal while it is
produced and retains the full bounded log as evidence. The prompt and status
line report the active VCS branch, the default component, the configured
sandbox backend, the default model, and task-lock counts that distinguish
live locks from stale ones. Destructive operations (`task unlock --force`,
`agent remove --all`, `component accept --commit`, `vcs commit-accepted`,
`locks clean`) require an explicit in-shell confirmation.

### Markdown-first output and the interactive TUI

Bare `kvist` is the primary interactive entry. `shell [PROJECT_DIR]` remains
an explicit entry and the Reedline degradation path. `NO_COLOR`, `CLICOLOR=0`,
`TERM=dumb`, redirected stdout, and terminals too small for the layout select
line-oriented presentation. Explicit JSON/text formats, generated completion
scripts and internal effect-applier output retain their machine contracts.

The workspace captures child stdout/stderr without a shell. Its command
footer stays available during execution for interactive answers; Ctrl+C
requests cancellation, not rollback or replay. PageUp/PageDown and mouse wheel
browse output without editing input; Ctrl+Home/End reach history ends.

Until the [Sovra cutover](#sovra-decision-workspace), the Workspace **View**
menu selects **Kvist only**, **Skott only**, or **Split: Kvist + Skott**,
including while work runs. F3 cycles views; F4/F5 select Kvist/Skott, and F6
switches input focus in split view. A narrow terminal stacks the panes.
The Skott pane uses its standalone multiline
prompt and statistics; prompts use the project’s Skott configuration and
sandbox. Free-form sessions retain their conversation between prompts and
view changes. During a protected native task the Skott pane shows live
model and tool events, including each tool proposal with its path or
destination, read range/search, dependency identity or decision summary as
applicable. Details are bounded and redacted; raw argument objects, edit
excerpts and payloads are not displayed. The pane also shows the reasoning
effort sent on the current request, or `unknown` before it is observed.
The pane cannot change the approved task's model or effort. Its prompt sends
supplemental guidance through the
private supervised control, which the workspace enables on its owned task
subprocess; the independent-review boundary still rejects
guidance. Free-form prompts cannot run concurrently with a protected task.
After the run, F7 switches between the last task and the free-form session.
Kvist shows the current turn on one replaceable line and writes final task
statistics to its own transcript.
Tab/Shift+Tab navigate completion, Enter accepts a visible candidate before
submission, Up/Down recall command history, F1 opens help and F2 settings.
Escape dismisses completion first, otherwise returns one menu level, and opens
the unified menu from the workspace. F2 opens that same menu from every overlay;
it cancels any pending confirmation without authorizing its action. Submenus retain
their parent cursor/filter and do not clear the command draft. Pasted newlines are input, never a batch
execution request. Destructive confirmations remain explicit.
Persisted settings, including appearance and component shortcuts, cannot change
while an owned command is active. Read-only inspection and transcript navigation
remain available.

### Sovra decision workspace

This section records the existing Bark plan. The
[Sovra proposal](../docs/proposals/decision-engine.md) would move the
interactive experience to Krona; that change is not part of this contract.

At cutover, **Decisions (Sovra)** replaces Split in the Workspace View menu
and in the F3 cycle. F6 opens Sovra while idle or while work runs, including
from Skott. F4/F5 keep selecting the existing full-screen views. Entering
Sovra does not change the workspace's component focus or either prompt draft.
The ordinary Kvist status and new decision notices then point to Sovra and
show the count when known. They do not duplicate the choices or background;
existing transcripts, failure/recovery information and explicit CLI inspection
retain their behavior.

Sovra opens a project-wide inbox of tasks in `awaiting-decision`, by component
path and queue order. It distinguishes an empty inbox, an empty filter result,
and incomplete inspection. Enter opens the focused decision. The choices view
shows the question, consequence and recommendation when available, with
actions to browse the background, discuss or dismiss. Esc from Blad or the
Skott discussion returns to Choices; Esc from Choices returns to the inbox
without changing the decision; Esc from the inbox returns to the originating
workspace view. A saved filter need not be cleared to leave; Esc first leaves
filter editing if it is active.

Preparing a plan does not choose or approve it. The explicit **Apply choice
and schedule** action in the final preview approves only the reviewed,
authenticated resolve plan shown, without `--continue`, auto-commit or
implementation acceptance. **Dismiss decision** is a separate, confirmed
action that records a reason and returns exactly that pause to `pending`
without retiring or completing the task. No other task or intent changes on
dismissal. Withdrawal stays in the existing explicit command path.

If execution owns the target component, Sovra can record either exact approved
action for later application. **Approval queued** means the decision remains
open, not that its task is runnable. Maerg attempts those actions when the
target becomes available while the workspace is open, and checks retained
actions when it is reopened. Other components' runs do not prevent
application. **Applied** means the ordinary guarded mutation has finished
with durable evidence; **Needs review** means current inputs no longer match,
or a recovery fence needs attention. A target that changed never inherits a
previous approval. If there is no exact plan to approve yet, the operator
can save a preferred direction during the run, but it does not schedule
anything. No Sovra action directly starts, restarts or stops a task run.
An existing run may pick up newly ready work through its normal scheduler.
An applied or queued action returns to the inbox; queued decisions are still
inspectable there, and the next open decision is highlighted when possible.
After the final resolution the inbox remains open with an empty state.

In the embedded Skott discussion, only explicit send contacts the configured
decision-support model. Questions and replies are scoped to a decision
revision. The discussion cannot steer the running task, access workspace
tools, or approve any action. Cancellation there targets only the advisory
request. On unavailable evidence, configuration or provider capacity, Sovra
explains the limitation and leaves the decision accessible.

### Workspace transcripts

Transcript segments live in private `.kvist/transcript/` directories (project
scope) and component `.kvist/transcript/` directories (focused scope).
Segments target 1 MiB at top-level Markdown block boundaries; an indivisible
block is limited to 16 MiB. Oversized blocks produce an explicit capture error
and cancellation rather than truncation or broken Markdown. The global
scrollbar allocates equal bands to segments and tracks rendered lines within
the selected segment; it does not pretend all historical line counts are
loaded. There is no automatic history deletion.
Ctrl+D with empty input closes child stdin (EOF), or exits when idle. Ctrl+Q
uses the same Quit action as the menu: idle exit, or explicit cancellation/quit
confirmation while a command is active, followed by cancellation/reaping.
Each bounded page is an independent
Markdown document; reference links and footnotes do not resolve across pages.
The viewport loads one bounded segment at a time and navigation crosses
segment boundaries. History is local diagnostic
state, not acceptance or compliance evidence. Recording failures are fatal to
the workspace rather than silently losing interactions.

Every command reports its result as a well-formed Markdown document that is the
canonical description of that result. The interactive shell renders that
document with the `blad` renderer inside a full-screen terminal UI in the shape
of the `skott` layout:

- **Status heading.** Shows the active component together with its state and
  task progress, plus the VCS branch, sandbox backend, default model, and
  live/stale lock counts. When no component is selected the heading shows the
  whole project and the shell operates on the project; when a component is
  selected it is auto-selected as the default for every command that expects a
  component, so the operator is never asked for it and it is pre-filled.
- **Main transcript area.** A bounded on-screen window with a scrollbar over a
  durable, per-component, disk-persisted record of every interaction (commands
  and their rendered Markdown output). The record is unlimited in size and
  splits into successive files when one grows too large. The operator can
  scroll back through the session. Switching component clears the transcript
  area and restores that component's former transcript when the operator
  returns to it. The transcript is local uninspected state, not compliance
  evidence.
- **Command footer.** The same command surface as the CLI with full
  tab-completion (static from the clap surface, dynamic from the project
  state) and keyboard-shortcut help rendered the same way `skott` does it.

  The menu exposes Components, Role assignments, Models, Appearance, History,
  Help, Quit and a running-command Cancel action. Lists preselect and mark their
  current entry independently of cursor movement. Components use a searchable
  selector with bounded recent/pinned shortcuts, not a tab per discovered component.
  Role assignments show all three predefined roles, provider/model, effective
  effort, source and approval implications. Per-role edits retain task-kind role
  selection. Effort `Default/inherit` removes the role override; `none` is explicit.
  Menus never silently modify an active command's pinned configuration.

  Model inspection is local and displays actual profile provenance, enabled state,
  backend/model and known capabilities/references. Add and Check are explicit
  bounded host operations using existing setup/verification; their acknowledgement
  is separate from opening the menu. Enable/Disable and Remove target the selected
  registry definition, refuse stale definitions and current-project/user role
  references, preserve unrelated entries and disclose shared-consumer/fallback
  effects before TUI confirmation. Explicit CLI mutations have the same domain
  validation and source/scope requirements. Provider credentials and unknown
  capability facts are not displayed or inferred.

The TUI degrades to the plain-text line-oriented shell when the terminal cannot
host it, and the plain-text degradation contract of `REQ-INTERACTIVE-SHELL`
still applies. The stable `status --format text` and `--format json` report
forms are unchanged for non-interactive consumers.

Bare `task run COMPONENT_DIR` runs the whole selected component: it iterates
the component's tasks in dependency order, running each ready task. It never
auto-resolves a decision or unblocks a blocked task; it reports waiting work
and leaves durable task state for explicit decision resolution or recovery.
It respects the same locking, policy-approval, and evidence guarantees as
`task run`.

## Required interfaces

ADR 0015 retains maerg as the authority host for shared Sav mechanisms.
Provider configuration is resolved through the shared registry; role bindings,
task grants, dependency decisions and canonical evidence remain maerg-owned.
Live diagnostics may be observed independently without starting Skott workspace
tools. Control capability does not authorize changes to intent or grants.
Unsupported external-agent/task combinations fail before execution.

Kvist requires:

- `sav.library/v1` for prompt acquisition, command rendering,
  profiles, setup, process supervision, and model transports;
- `blad.library/v1` for Markdown rendering in the interactive TUI, with the
  renderer's theme, width, and panel background supplied by the host so the
  rendered output matches the TUI's theme;
- a selected Git or Jujutsu repository for durable-artifact tracking checks;
- an independently installed runner implementing
  `kvist-sandbox-probe-v1` and `kvist-sandbox-request-v1` for task execution,
  together with an approval-bound enforcement backend executable configured as
  an absolute `[sandbox] backend` path;
- canonical supported package-source services for explicitly approved
  dependency acquisition;
- operating-system filesystem, process, terminal, and user-state services.

Core inspection does not require any external agent or network interface.

## Data and schemas

All current formats are version 1 and independently versioned:

- `kvist.toml`: strict TOML configuration;
- `VISION.md`: `kvist-vision-version` marker;
- `ARCHITECTURE.md`: `kvist-architecture-version` marker;
- `ROOT_CONTRACT.md`: `kvist-root-contract-version` marker;
- component intent documents: version markers and exact required Markdown
  headings;
- `TODOS.yaml`: strict YAML schema implemented by typed Rust parsing with
  unknown fields rejected;
- `IMPL.md`: version marker and required heading;
- status JSON: `format_version: 1`, with `root_artifacts` (path + status
  pairs in stable artifact order), `root_diagnostic`, and `guidance`
  alongside `project_state`; the stable text report carries the same data as
  `root-artifact:` and `root-diagnostic:` lines plus a `Next Step:` line for
  every non-current project state;
- attempt logs: bounded JSON Lines evidence;
- sandbox request: `protocol_version: 1`;
- Rust native cache receipt (`.kvist/cargo-cache.json`): only `schema_version: 1` and
  `lockfile_digest`; host paths, timestamps and file inventories are absent;
- optional shared vendor policy (`.kvist/vendor.toml`): native TOML 1.1,
  `[limits]` fields/defaults defined by `roetter::VendorLimits`;
- toolchain manifest (`.kvist/rust-toolchain.json`): `schema_version: 1` with
  the pinned channel, toolchain root, cargo path, cargo content digest, and
  provisioning timestamp.

No external schema file is currently normative. JSON Schema export for
machine-consumed formats is permitted later; the contract must then state the
exact dialect and whether the schema or Rust parser is authoritative.

The queue `component` mapping contains:

- `requirements_revision`
- `contract_revision`
- `design_revision`
- `parent_contract`, null at the root or `{ path: "../CONTRACT.md", revision }`
- `revalidation` with state, timestamps, and attributable causes

Every revision is `sha256:` followed by 64 lowercase hexadecimal digits.

## Behavioral guarantees

Discovery is lexical, bounded, and never follows link-like paths. A directory
is a child component when at least one required adjacent artifact exists; all
intermediate component hierarchy rules apply. Artifact reporting order is
`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`, `IMPL.md`.

Status precedence is unsupported version, invalid, missing, stale, blocked,
then current. It computes exact UTF-8 byte digests without persisting derived
staleness. Local mismatch causes are:

- `component-requirements-revision-changed`
- `component-contract-revision-changed`
- `component-design-revision-changed`
- `parent-contract-revision-changed`

Canonical queue serialization preserves task declaration order, stable field
order, two-space indentation, LF endings, sorted set-like lists, and normalized
timestamps.

A task is ready only when pending, current, and all explicit and transitive
predecessors are completed. Completed task IDs are terminal. Queue writes,
policy approvals, attempt records, and test verification follow the atomicity,
locking, and evidence guarantees stated in the requirements.
Any fenced task or unresolved authenticated attempt fences every queue writer
in that component until its exact recovery finishes; read-only inspection
remains available. A completed authenticated recovery chain remains terminal
historical evidence after the recovered queue digest has been verified, so
later legal queue updates do not re-fence it.

`prompt` host execution requires `--allow-host-execution`. It is never
represented as sandboxed. `task run` now emits the redefined version-one
sandbox request: a closed, typed value with an explicit phase, argument vector,
working directory, environment, network capability, resource limits, and
approval-bound grants. Before serialization the maerg resolves `argv[0]` to a
canonical, non-symlink executable (a bare name only against an explicitly
present request `PATH`, with no ambient host fallback) and replaces `argv[0]`
with that canonical path; every grant source is canonical; the request policy
identity is the authenticated execution-approval digest; the toolchain identity
is the content digest of the exact resolved `argv[0]` executable, exposed as a
narrow read-only toolchain grant for that executable (a full immutable
toolchain-set approval is later work); and resource limits use bounded defaults
and options that never exceed fixed safe maxima, failing closed on overflow
rather than saturating. An authoring request grants read-write access to the whole current component
directory minus the excluded paths — the five Kvist intent and record documents
(`REQUIREMENTS.md`, `CONTRACT.md`, `DESIGN.md`, `TODOS.yaml`, `IMPL.md`), the
component's `.kvist` state and evidence, its `.git`, and any sub-component
directory — and mounts each excluded document as read-only context at a disjoint
destination. No writable ancestor may expose an excluded document, the
component's `.kvist` or `.git`, or a sub-component directory. The agent may read
the whole current project and approved dependency source within bounded per-file,
per-turn, and directory-depth limits. When an exclusion cannot be correctly
identified, or when no writable path remains, `task run` fails closed rather than
granting the component root. It emits none of the
retired `program`, `arguments`, `mounts`, or `context_files` fields. The
independently installed runner strictly parses and validates this request and
rejects the retired shape. Bubblewrap enforcement remains fail-closed;
there is no fallback to a legacy request or host execution.
The maerg builds fallible typed mediated-acquisition and offline-verification
plans with distinct canonical UTF-8 host sources and fixed sandbox
destinations. Native acquisition is exactly `cargo fetch --locked`, with
incremental writable selected registry/Git data, private administrative home,
isolated manifest/lock snapshot and separate scratch. Lock identities are
rechecked before the small receipt is published; no default generation copy
or promotion occurs. Native verification is exactly
`cargo test --offline --locked` with denied network, read-only selected data and
separate private administrative/target scratch. Native admission uses the exact
offline/locked metadata operation. Strict acquisition configuration controls
package-source authority; protected model-requested acquisition remains refused.

Language support is declared per language with executable evidence. Rust is
first-class for verification: `kvist task verify` routes Rust projects
(`Cargo.lock` present) to the closed offline Cargo topology and runs exactly
`cargo test --offline --locked` network-denied against native cache data. Every
other **vendored** project is routed to the shared offline language topology
(ADR-0013): vendoring is enforced, the language's vendored material is mounted
read-only with the lock-file digest identity, one disjoint writable scratch is
granted at the fixed Cargo scratch destination, the network is denied, and the
language's canonical offline test command runs against the host system
toolchain — Go: `go test -mod=readonly ./...`; JavaScript: `node --test`;
Python: `python3 -m unittest -v` against the mounted provisioned venv;
C/C++: the approved `[test_policy]` command (the build system is
project-defined), with the Conan home mounted read-only at its canonical host
path. Go, JavaScript, and Python are vendored-supported with end-to-end
evidence (`language_offline_e2e`); C/C++ is vendored-supported when its
end-to-end evidence is tracked and passing. Non-vendored projects
use the generic approved-test-command path: the per-component `[test_policy]`
command runs in the network-denied sandbox against host system toolchains
(the runner exposes filtered `/usr`, `/lib`, `/lib64` and `/bin` read-only),
with no vendored mounts and no `$HOME`. JVM and Ruby support zero-dependency
projects only. Container-based builds, toolchains without an offline/locked
mode, toolchains requiring ambient home/global mutable state, and GPU/
accelerator toolchains are explicitly unsupported. Each supported language is
backed by an end-to-end integration test that provisions a small real project
on the host and runs its real build/test offline inside the sandbox.
Offline verification never installs missing dependencies on the host; it fails
with guidance to run the explicit operator `kvist vendor` command first.

The Rust toolchain used by offline verification is pinned by the project's
`rust-toolchain.toml` or `rust-toolchain` when present (else the rustup
default), provisioned by `kvist toolchain` on the host, and recorded in
the `.kvist/` toolchain manifest. Verification resolves the toolchain
channel-explicitly, independent of the process working directory, and fails
closed with an actionable message when the pinned toolchain is absent or the
manifest no longer matches the on-disk toolchain. Rust authoring uses the
System/Toolchain grant variant described below, not the closed Cargo cache
or dependency-acquisition topology.

Explicit single-task implementation execution produces a pending human
disposition after agent and verification results are recorded. A separate
finalization action binds acceptance or blocking to the exact attempt and
scoped changes. Bare component runs instead complete verified execution and
create policy-controlled unaccepted checkpoints; final component approval is
still separate. Transport retries never replay prior tool effects.

An acceptance with `--commit` creates one local commit from a canonical set of
accepted paths and maerg-written state. Success also synchronizes those paths
in the Git index with the new commit. It leaves unrelated staged, unstaged,
and untracked paths unchanged and refuses any overlap or concurrent head
change. Commit automation does not push or amend. A commit failure does not
reverse acceptance; it returns the acceptance ID and leaves a retryable
versioned journal for `vcs commit-accepted`.

Dependency acquisition permits Cargo network access only in its distinct phase
and only to configured supported source authorities. Native
`cargo fetch --locked` uses private writable administration, selected writable
registry/Git data and an isolated lockfile workspace; lock drift fails without
receipt publication. It never mounts the user's whole Cargo home. Authoring and
verification remain network-denied; native verification uses read-only live
data and private administration with `cargo test --offline --locked`.
Explicit directory exports retain their separate publication/recovery protocol.

`agent setup` is the explicit acknowledgement for its single generated
qualification command. Kvist adds no filesystem, credential, executable, or
network restriction to that command and does not represent it as sandboxed;
the selected runtime and provider determine which available host authority
they exercise. The acknowledgement does not extend to subsequent provider
runs.

This section describes the target multi-turn agent tier. The current tier
performs a single, write-only authoring turn; the target tier runs a multi-turn
loop that persists the agent's intermediate reasoning in a per-run trajectory
and persists confirmed brokered effects, preserving Kvist's durable,
inspectable state rather than in-chat context. When `task run` executes an
external agent, the maerg performs each model turn on the host, outside the
effect sandbox. The selected model command must target a numeric loopback model
gateway; any other command is refused before any transport work with
`AgentCommandNotModelGateway`, so no agent command ever runs on the host outside
the effect sandbox. The maerg liveness-probes the gateway with a bounded TCP
connect to the resolved endpoint before issuing the model turn. The probe issues
no HTTP request, so it never loads, selects, or shifts a model slot; a gateway
that does not accept a connection fails fast with `LocalModelGatewayUnreachable`
and an actionable "ensure the model server is running and listening on
`{endpoint}" hint.

The loop advertises the closed authoring tool set (`read_file`, `list_files`,
`search_files`, `write_file`, `edit_file`, `request_dependency`,
`propose_decision`, `request_information`, and `report_result`), narrowed for
tests-only scopes. The broker reduces
each turn's untrusted tool intents to capability-bound effects under a
deny-by-default policy. Rejected file proposals receive tool feedback; other
denied intents may withhold the turn's effects.
`read_file` is honored within the read scope and logged to the trajectory but
produces no persisted effect. `write_file` and `edit_file` are reduced to the
writable component scope and applied by the maerg itself inside the effect
sandbox against a read-only staged-intent mount; the host never writes component
source or test files for an effect.
Same-file `edit_file` calls in one turn run in proposal order as one atomic
file replacement. Each `replace` must match exactly once in the result of
the preceding edits. Kvist gives every call a result. An invalid batch
(including more than 32 edits),
a mixture of `write_file` and `edit_file` for the same destination in one
turn, or a confirmed stale, missing, or non-text/oversized starting revision
writes nothing for that file. The model gets steering to inspect and revise
its request before reporting completion on a later turn. Other files are
independently eligible for application under the same turn-wide limits and
decision gates. There is no multi-file transaction or guarantee against
concurrent independent writers.
The broker does not count Rust braces to decide whether to apply an otherwise
authorized write. The approved verifier reports syntax errors through normal
verification and repair.
`request_dependency` is evaluated by the broker's dependency-origin policy rather
than executed inline: a request whose origin is an exact, pinned registry
revision or a public VCS origin with an exact pinned revision (never a private,
link-local, loopback, or unverified production address, and never a wildcard or
unpinned range) is recorded for review. Model-requested acquisition is refused
until an exact request-to-lock binding exists; approved host provisioning is
separate. A request outside the origin policy is surfaced as a decision.
`propose_decision` takes
`summary` (the choice), `intent_reference` (a local `REQUIREMENTS.md`,
`CONTRACT.md`, `DESIGN.md`, or `TODOS.yaml` path with `#section-or-task`),
`why` (what intent leaves open, material impact, and why work cannot safely
proceed), two to four `alternatives` (each with a distinct `action` and its
`consequence`), `recommendation` (one alternative and why), and optional
`patch` (a draft, never applied). The broker validates structure and citation
scope, not whether the cited intent actually leaves the choice open.
Incomplete or malformed proposals return actionable failure feedback in the
same attempt; no writes or dependency acquisitions from that turn are dispatched.
A later tool-free final report is required to enter verification.

A qualifying proposal records an impactful, uncovered decision for the user as a redacted proposal under
the component state directory and ends the run by placing the component in an
awaiting-decision state; the run harness transitions the task to that state and
never runs verification or jumps to completed. A decision never writes a protected
intent document. The human evaluates the actual significance and cited rationale.
Host-generated manifest and dependency policy escalations remain unchanged.
A run succeeds only when
the agent reports completion, no decision worthy of intervention remains surfaced,
and no dispatched effect has an unconfirmed outcome. Once such a decision is
accepted, `TODOS.yaml` MUST gain the tasks needed
to implement it and `IMPL.md` MUST become stale; the component then remains in the
awaiting-decision state until an updated advisory review is performed and accepted,
after which `IMPL.md` is rederived from the code.

When a role timeout is configured, its shared wall-clock budget covers the
liveness probe, model and brokered turns, reads, effects and retry backoffs.
Each per-attempt transport deadline is clipped to the remaining task budget
when present and the independent transport/profile ceiling. When
the gateway accepts but a turn still hits a transient availability failure — a
socket connection refused, timed out, interrupted, or reset error, a
slot-allocation timeout, or an overall transport timeout — the maerg retries it
up to three attempts with a short fixed backoff, then surfaces the error if it
never succeeds. Response-level failures (a non-success HTTP status, a malformed
or oversized response, or cancellation) are never retried, because they
indicate a real answer rather than an unavailable gateway. When streaming output
is requested, text deltas are relayed to standard output with the run's
redaction values applied; a streamed attempt that has already emitted text is
never retried. None of this retries, weakens, or changes sandbox authorization,
effect grants, policy approval, or output redaction.

## Errors and failure semantics

Rust authoring uses a bin-only PATH including `/usr/local/bin`.
Galla provides live read-only standard system trees, including sbin; this does
not grant host privileges. The maerg's explicit language-tool selection still
uses its fixed bin-only search policy.

For components with a local `Cargo.toml`, authoring prepares every validated
standard-layout host Rust installation read-only at `/rust/toolchains/N`.
Generated registrations/settings are mounted at `/rust/rustup-home`; shared
`sav::offline_rust` scripts initialize `RUSTUP_HOME=/tmp/rustup-home` in
invocation scratch. The project pin takes precedence; otherwise the host default
is preserved and `rustup default <installed-name>` changes only that invocation.
Cargo/compiler/doc and companions share selection; PATH Cargo is offline/locked
against the read-only project vendor registry (empty if absent). Local Cargo
metadata is mounted read-only, not exposed as a writable component ancestor.
No user Cargo config/credentials or host settings are mounted. Invalid/unsafe
or over-bound installations fail explicitly. Non-Rust generic authoring retains
the explicitly approved environment and requires no Rust. Verification retains
its separate pinned, vendoring-enforced Cargo topology.

Rust authoring also materializes read-only build context at `/rust/project`,
preserving project-relative workspace paths, root/local Cargo metadata and
declared local dependency source. Workspace members and local path dependencies
must be regular, non-link Cargo roots inside the project. Preparation is bounded
to 128 crates, 100,000 source entries, 32 MiB path state, depth 128 and 30 seconds.
Members may use literal paths or a whole-directory `*` segment; other member
glob syntax fails explicitly. Hidden/operational roots, generated caches and
provider component intent/state are excluded recursively. Providers nested in
writable component implementation/test roots fail preparation rather than
retaining writable host aliases. This is explicitly approved
build-resource context (ADR 0014), not additional prompt context or peer writes.
PATH Cargo selects the authored component's build-view directory. Compiler/
formatter wrappers map its source arguments back to `/workspace/component`,
retaining normal source writes there. Existing writable source/test directories
remain live in the build view so newly authored targets are discovered. Synthetic
ancestor directories are private sandbox backing, never writable host ancestors.
Explicit concrete Cargo paths are not
rewritten. External dependencies still require pre-provisioned vendoring.

Invalid, oversized, unsupported, non-UTF-8, missing, non-regular, or link-like
artifacts fail or are reported according to the read-only command contract.
Kvist does not silently migrate, truncate, repair, overwrite, stage, commit, or
approve user state.

Initialization and multi-artifact creation check conflicts first but are not
multi-file filesystem transactions. A failed operation reports the durable
state left on disk for explicit recovery.

Task execution distinguishes spawn, timeout, output-limit, policy, runner,
agent, verification, gateway-unreachable, and lifecycle failures. A selected
model command that does not target a numeric loopback gateway fails the turn
with `AgentCommandNotModelGateway` before any transport work. An external model
turn to a loopback gateway is liveness-probed first and runs under one shared
wall-clock budget; only its transient availability failures are retried a
bounded number of times within that budget before the gateway-unreachable
failure is surfaced, and response-level failures are never retried. A turn whose
intents were dropped, or whose authorized effects did not all apply, fails
closed with the bounded redacted reason recorded in the log. Failed
verification blocks the task with bounded redacted evidence. Retained locks or
a trailing prepared
record fence further writes until explicit recovery. Target recovery can
reconcile only digest-proven state; uncertain source effects remain fenced for
human disposition.
`task unlock --force` bypasses only the confirmation prompt: it refuses a
demonstrably live, changed, replaced, malformed, or fenced lock state.

Commit recovery operates only on an already accepted canonical set. A changed
accepted path, expected head, signing policy, backend identity, or repository
selection prevents commit creation without altering the accepted files or
acceptance record.

## Security and authority

Repository files, schemas, prompts, configuration, paths, environment values,
external commands, and subprocess output are untrusted. Commands are split and
spawned directly by Kvist without shell expansion. A selected provider remains
an external trust boundary and may implement its own subprocess behavior. Host
prompt execution inherits the user's full authority only after explicit
acknowledgment.

Sandbox approval is bound to canonical project/worktree identity, the exact
bounded `ROOT_CONTRACT.md` digest, runner identity, and the canonical path and
content digest of the approval-bound Bubblewrap enforcement backend, exact
policy bytes, typed grants, supported package sources, command and toolchain
identity, and a user-owned authentication secret outside the repository. The
availability probe must report the approved runner digest and the exact backend
kind, path, and digest, and the backend bytes are rehashed and revalidated
immediately before execution. Runners and enforcement backends inside the
selected worktree or project root are rejected. Every execution phase receives
only its
approved paths, network capability, environment, and bounded resources.

Model transport and credentials are not dependency-acquisition capabilities.
Initial task agents are local. A future remote agent uses host-owned model
transport and credential references plus typed tool requests; mounting ambient
provider state into the effect sandbox is outside this contract.

Git commit creation uses an isolated index and verifies the resulting tree
before an atomic expected-head branch update. Repository-controlled hooks are
not invoked by default. Signing is explicit and a required signature cannot
degrade to unsigned output. Unsupported write-capable VCS backends, including
initial Jujutsu support, fail before changing repository state.

Secrets must not be persisted in project configuration, task queues, prompts,
logs, schemas, or evidence. Configured literal redactions and output bounds
apply before durable attempt evidence is written.

## Compatibility and verification

This pre-release contract intentionally has no compatibility or migration
commitment. Each artifact keeps an independent version marker so compatibility
can be declared precisely before launch.

Contract behavior is verified by CLI, filesystem, schema, VCS, task lifecycle,
process, and Linux sandbox integration tests. `IMPL.md` must be derived
independently from observed code. Compliance requires a separate source-blind
comparison with `REQUIREMENTS.md`, this contract, and `DESIGN.md`.

Workflow/recovery integration fixtures use bounded native artifact templates,
independent of repository-document growth. They retain the same context
limits, execution approval and lifecycle checks; production behavior and
real repository-layout/runner checks are unchanged.
