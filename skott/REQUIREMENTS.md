<!-- kvist-requirements-version: 1 -->

# Skott — Requirements

## RUN-REQ-NATIVE-SOURCE-ADMISSION

Explicit `--vendor --check` MUST retain process-free canonical catalogue checks.
When native Git/alternate-source mapping cannot be established cheaply, it MUST
use the shared bounded offline/locked Cargo metadata admission with an explicitly
selected installed host Cargo. This operator check MAY update native Cargo
administration or extract already cached sources, but MUST NOT acquire missing
dependencies, compile, resolve a lock or mint a receipt. Disclose that authority
before the process. Missing sources and unsafe source mappings MUST fail clearly;
matching lock-only receipts MUST NOT substitute for current native admission.
Provisioning MUST retain shared missing-only native acquisition and admission.
Runtime remains live/read-only and MUST NOT become source-content attestation or
depend on successful Git/alternate-source admission to enable independent tools.
Tests MUST cover actual Git check success, offline failure after cache removal
despite a matching receipt, and unchanged project lock/receipt.

This human-requested admission followup has an explicit scoped advisory exception;
no acceptance/receipt or implementer certification is recorded. Independent
observation/security/comparison remain parent-arranged.

## RUN-REQ-NATIVE-CARGO-CACHE

Under ADR 0020, workspace Rust MUST reuse the explicitly selected host
Cargo cache (`CARGO_HOME`, otherwise `HOME/.cargo`) through the shared dependency
provider. Available registry and Git data roots MUST be live read-only resources
at disjoint sandbox destinations; no package copies, file inventories, receipt
gate, automatic acquisition or host-cache fallback are permitted.
The host home, cache credentials/configuration and administrative files MUST
remain unexposed. Cargo administrative writes MUST use private sandbox state.
Resource-root changes MUST refresh on the next tool without a restart. Missing
sources MUST produce offline Cargo-local diagnostics without disabling installed
compiler or independent tools. Cargo remains offline, not forcibly locked.
Explicit dependency provisioning MUST call the shared native-cache backend and
acquire only missing material; export remains a separate provider operation.
Tests MUST cover read-only grants/privacy, private administrative writes, reuse,
live root replacement, missing-source failure and real offline compilation.
Pinned toolchains, context/write scope and generic denied-network System/
Authoring topology remain unchanged.

This exact scoped human-requested intent/task bundle has a deliberate local
advisory exception while receipts are unavailable. No acceptance or receipt is
recorded; independent observation/security/comparison remain pending.

## RUN-REQ-LIVE-WORKSPACE

ADR 0019 deliberately replaces this component's earlier complete-file limits,
implicit digest-bound read continuation, frozen installed-resource/lock/vendor
checks, forced locked workspace Cargo, reader leases and categorical shell
filters. This section governs those superseded policies below.

All native file operations MUST accept arbitrarily large regular source files
using bounded working memory, not a whole-file allocation or size rejection.
Read pages MUST observe current data without an implicit expected revision;
explicit requested preconditions remain optional. Search MUST support bounded
resumption within a large file, with truthful offsets, line/coverage metadata
and actionable continuation. Mutation MUST preserve unrelated bytes and modes,
atomic publication, exact matching and protection against lost concurrent edits.
Digest guards for edits/append/patch MUST be optional, not mandatory boilerplate.

Host resource edits MUST be visible without fingerprint/digest violations,
manifest readiness gates, reader leases or mandatory restart. Changed installed
selection/inventory/native-cache topology MUST refresh automatically at
the next tool. Missing packages MUST affect only actual dependency-using tools.
Workspace Cargo MUST remain offline without forcibly adding locked resolution.
Read-only dependency data and non-writable installed enforcement resources MUST
remain protected from sandbox writes. OS confinement replaces recursive
host-symlink inspections and categorical command-name filters.

Bounded protocol payloads/results, working memory, per-call work/cancellation,
open descriptors and process counts remain host-protection safeguards. Explain
limits and ordinary missing-path/stale-mutation errors precisely; continue safe
independent work. Tests MUST cover large reads/search/mutations, host changes
between calls, automatic resource refresh, absent/stale receipts, actual native
execution and denied unapproved outside effects.

This human-requested bundle has an explicit local advisory exception while
receipt enforcement is unavailable; no compliance/acceptance is implied.

## RUN-REQ-OFFLINE-DEPENDENCIES

`--vendor` MUST provision existing locked Rust dependencies through the common
dependency library without model configuration or Kvist project artifacts.
`--check` MUST be offline and acquisition-free, with process-free canonical
checks and explicitly disclosed native metadata admission otherwise; `--offline` MUST select cached-only Cargo
provisioning. Host authority, network behavior, scope and recovery MUST be
disclosed before effects; no model tool or automatic startup download is added.
Unsupported languages MUST fail explicitly. Future language support needs
shared provisioning and actual tested offline environment wiring, not just
language-tool discovery.

Explicit provisioning/checks retain their shared native-cache validation. Workspace
runtime MUST use available native registry/Git roots without a mandatory
receipt or locked-catalogue gate. No default directory-source replacement or
host Cargo configuration is generated or copied into the sandbox.
Existing dependency-free/local builds, read-only dependency data, offline Cargo, no host
credentials, no auto-installation and toolchain selection MUST remain intact.
Provisioned dependency changes MUST refresh at tool boundaries without restart
or prompt replay.
Tests MUST cover real CLI provisioning, canonical checks with no effects,
acquisition-free native admission, offline native
compilation/tests, stale/malformed inputs and failures.
Rust preparation timeout diagnostics MUST state the actual 180-second budget,
separately from per-tool preflight and execution. Native Rust verification MUST
exercise installed compiler/target selection, build/run, unit/integration/doc
tests, formatting, Clippy, documentation, locked registry/Git dependencies and
the existing isolation assertions; availability is not a promise of arbitrary
system libraries, credentials or out-of-workspace path dependencies.
Skott MUST NOT copy dependency package contents or hash their file inventory.
Available native registry/Git roots MUST be read-only at `/rust/cargo-registry`
and `/rust/cargo-git`, outside the writable workspace. Runtime MUST NOT require
a shared read owner or reject legitimate directory/lock replacement; direct
host source edits are left to Cargo's native checks. Explicit provisioning uses
shared policy limits/defaults. Explicit `--force` reconciles native receipt
metadata; complete cached sources remain reusable and missing-only acquisition
retains the explicitly selected offline/network authority. Portable directory
exports are separate shared-provider operations, not the Skott default.

This human-requested Rust consolidation has a local advisory exception while
receipts are unavailable; observations/reviews are not acceptance.
The user-directed 2026-11-07 simplification deliberately replaces the older
copy/content-attestation policy using the same local advisory exception.

## RUN-REQ-STANDALONE-BOOTSTRAP

Skott MUST run against ordinary directories without Kvist intent artifacts.
Missing configuration, including an explicitly named absent file, MUST explain
how to create configuration and configure or reuse shared provider profiles.
Configuration creation MUST be explicit, offline, private, atomic and
no-clobber; it MUST NOT start providers, tools or the terminal UI.
An unconfigured starter MUST identify the remaining setup steps rather than
invent a model. An explicitly selected shared native profile MAY initialize a
ready-to-load configuration by reference, retaining its provider and source
without copying workspace paths, sandbox settings or provider facts.
Invalid, disabled or external selections MUST fail without creating a file.
Generated configurations MUST leave the workspace unpinned.

Mapping the exact sandbox workspace root to its prepared host source MUST
preserve canonical path syntax. Root listing, discovery and search MUST work
outside this checkout without weakening traversal, link or mutation checks.
Regressions MUST cover config creation/refusal, profile reuse, missing-file
guidance and actual sandbox root discovery in a non-Kvist directory.

This user-requested standalone repair has an explicit local advisory-review
exception while receipt enforcement is unavailable. Independent observation
and source-blind comparison remain separate from acceptance.

## Shared registry configuration acceptance (ADR 0015)

Skott MUST consume shared named profiles without importing provider facts.
Shared setup MUST work without an existing Skott config. Loaded-model discovery
MAY only influence implicit interactive defaults, never an explicit selection
or a headless task profile. Native overrides MUST use Sav's shared validation.
An application-local default MAY bind a shared native profile by name without
copying model/provider facts; invalid or incompatible bindings MUST fail closed.

## RUN-REQ-SHARED-RUNTIME

Skott MUST consume Sav's shared registry/resolver and native mechanisms rather
than maintain a conflicting provider catalog. TUI and headless execution MUST
retain equivalent authority and runtime behavior. Native and external-agent
backends MUST be visibly distinct. Shared setup MUST disclose authority and
possible billing and MUST NOT grant subsequent execution.

Shared-profile CLI tests MUST isolate both `HOME` and `XDG_CONFIG_HOME` so
ambient user registries cannot supply additional models or invalidate fixtures.
This human-requested test-only correction has an explicit advisory exception
while review receipts are unavailable; runtime authority is unchanged.

Skott MUST support bounded read-only replay/follow of live runtime journals
without requiring provider configuration or owning the run. Closing the viewer
MUST NOT cancel execution. Cancellation and guidance MUST be separate explicitly
authorized operations, display truthful acknowledgements and preserve the run's
existing grants and context. Protected task inspection MUST NOT expose Skott's
workspace executor as a fallback. Private logs are not canonical evidence.

## RUN-REQ-EXTERNAL-SESSION

Native and ACP external profiles MUST be selectable through the same model
selector, terminal UI, and `--headless` entry point. Shared Copilot and Gemini
profiles saved by setup MUST be selectable regardless of execution scope and
MUST NOT require a prompt to open the terminal UI. Without explicit
`--allow-host-execution`, effects MUST remain in Galla, with no host network
access. An ACP profile MAY declare a bounded, model-message-only relay to a
local model or to a hosted provider's inference adapter on the host. Neither
this grant nor sandbox-local networking authorizes external network access.
The relay MUST ship as part of the Rust binaries, start only for a confined
prompt with an inference grant, and require no separate install, editor,
JavaScript runtime or persistent daemon. Hosted inference MUST delegate sign-in
and refresh to the provider using its existing account; Kvist MUST NOT store
tokens or integrate with password managers. A shared profile MUST
retain its provider and model identity independent of execution scope. Skott
MUST reject local definitions that reuse an enabled shared Copilot ID and
refuse a hosted prompt when its provider cannot be reached in the selected
scope. It MUST NOT switch to a local model or silently run on the host.
If the relay cannot connect to the declared local server, Skott MUST identify
the endpoint in the error without falling back to host execution.
Explicit host execution in either entry point MUST NOT start Galla or
impose a default turn count. Shared Copilot and Gemini profiles MUST use
their non-interactive prompt CLI by default on the host. The operator MUST
be able to select ACP explicitly. Skott MUST NOT widen provider permissions
to restore prompt mode or retry a prompt on another transport after dispatch.
Optional `--max-results` MUST count
successful completed answers, not model/tool turns, for either profile and
either execution scope. An incomplete, refused, or cancelled run MUST NOT
consume the allowance. A provider interruption following a permission denial
MUST NOT be reported as operator cancellation or a completed answer.

Agent-reported reasoning, tool lifecycle, and usage MUST be presented through
the same live transcript and statistics as native events. Missing measurements
MUST remain unknown, and external tool observations MUST NOT be treated as
native tool dispatch or effect evidence.

Skott MUST support a sandboxed external-agent backend as a
first-class path, distinct from the opaque host runner and the native loop.
It MUST place the Copilot CLI itself, its built-in file tools and every local
subprocess, inside a Galla sandbox and drive it through Sav's ACP session
backend. Skott MUST own the workspace grant, the inference channel,
presentation, and operator controls; Sav MUST own protocol, mapping and
lifecycle; Galla MUST own the namespace and reap its descendants. The existing
opaque host runner and the native loop MUST remain unchanged.

Provisioning MUST be explicit and versioned: Skott MUST resolve the actual
Linux executable/bundle (including interpreters and libraries), record the
observed version and runtime identity, and MUST NOT install, auto-update, or
acquire dependencies on run startup. The profile MUST pin the backend,
transport, selected model, workspace, and network policy for the run. The
launch target MUST be an absolute, shell-free argv with sandbox-relative paths
and a purpose-built environment: private `HOME`/`COPILOT_HOME`, a Skott-
supplied secret-free provider configuration, and no inherited host tokens,
credential sockets, SSH agents, Docker sockets, or operator controls.

The workspace grant MUST be minimized. A writable mount MUST permit direct
writes throughout that mount; `.gitignore` and Copilot tool settings MUST NOT
be exclusions. Secrets, canonical Kvist artifacts, logs, and control files
MUST stay out of the granted tree; Git administrative state MUST be excluded
initially unless deliberately included in a disposable scope. No host sockets
or special files MUST be exposed through workspace grants. Project hooks,
plugins, extension servers, and user settings MUST NOT be auto-trusted; the
run MUST start with file/search/shell tools, no remote MCP or native Copilot
delegation.

Launch control MUST be separated from payload input. Skott MUST build a
versioned Galla session request with bounded launch metadata passed on a
dedicated descriptor and stdio reserved for ACP. The prompt MUST NOT be passed
through argv. The Skott owner MUST hold the session and cancellation
capability; Galla MUST own and reap the namespace. One-shot v1 behavior for
existing tools MUST be preserved.

The inference boundary MUST use a run-private relay on sandbox loopback
crossing the boundary only via an explicitly granted IPC capability. The
broker MUST bind one approved upstream and model server-side, construct its
own credential-free request, and never run tools on the provider's behalf. It MUST allow
only `POST /v1/chat/completions`; it MUST reject arbitrary authorities,
redirects, payload-supplied authorization headers, and unrelated endpoints.
Request and response size, concurrency, idle and total time, and observable
model usage/cost MUST be bounded. Broker lifetime and cancellation MUST be
tied to the run. The channel MUST carry only inference, not arbitrary HTTP,
command spawning, or credentials. Hosted model I/O MUST use the exact
selected provider and model; mismatched or unavailable responses MUST fail.
Qualification MUST distinguish an offline protocol handshake and synthetic
model I/O from an authorized live account and inference-only provider test.

Presentation: Skott MUST expose the same backend in TUI and headless mode
with a scope badge and a readable, bounded, redacted host-owned transcript. It
MUST NOT copy the opaque runner's raw-byte logging into the new path. Frame
sizes, queue lengths, and total throughput MUST be capped; protocol and stderr
MUST stay separate. Interactive permission dialogs or a preapproved headless
policy MUST only narrow the sandbox grant. Lifecycle: cancellation MUST
acknowledge, ask ACP to stop, and enforce a deadline before tearing down the
sandbox and broker. Dropping an observer MUST NOT cancel the owner; a
mandatory recording failure MUST. The run MUST report whether the agent
finished, was denied, failed, was cancelled, or left uncertain edits. Process
exit MUST NOT be presented as human acceptance or rollback. Follow-up prompts
MUST be supported at turn boundaries; there MUST be no persisted Copilot
resume. Live steering, resume, token or tool limits MUST be exposed only when
the selected transport implements them.

## RUN-REQ-PROMPT-STEERING

Optional private IPC controls MUST be explicitly enabled and MUST NOT expose
the capability to model context or durable run records. They MUST reject idle
guidance/cancellation, disabled recording and unconfined host execution, remove
owned endpoints during teardown, and use the same active-task mailbox as local
submission. Tests MUST cover both actual interactive and headless entrypoints,
including a quiet provider and a later prompt after rejected idle cancellation.

When a user submits a prompt while an autonomous task is running, the submission
MUST be treated as steering guidance for the active task, not a replacement
task. The original task objective, conversation context, completed filesystem
effects, observed tool results, and per-prompt budgets MUST be preserved. The
steering message MUST be delivered to the model at the next safe interruption
point during generation, backoff waits, or between tool calls. Tool execution
itself is not interrupted. The UI MUST report separate acceptance,
interruption, and model-context-delivery states. Steering during shutdown is
not delivered. Steering must never create a new session or use the new-session
replacement path. Rapid consecutive steering submissions MUST be delivered in
submission order.

The real interactive submission path and in-process headless/library controls
MUST use the same bounded mailbox. Tests MUST demonstrate running submissions
do not become a second task after completion, and post-completion submissions
are separately classified. Guidance queue rejection MUST remain actionable
without losing the interactive draft.

## RUN-REQ-RESPONSIVE-LIFECYCLE

Interactive startup MUST render an editable prompt before provider discovery,
language/toolchain preparation, or model budget discovery completes. Independent
model and toolchain discovery MUST run concurrently. Submitted prompts MUST be
held until validated resources and the selected model are ready; background
selection MUST NOT override an explicit CLI or interactive model choice.
Startup MUST report concise toolchain availability and model/context status,
retaining exact resource identities in the private journal rather than the
normal transcript. Discovery failures MUST remain visible and MUST NOT enable
unvalidated tools. Quit MUST restore the terminal before waiting for owned
workers, cancel discovery and provider waits, and prevent queued prompts from
starting after shutdown. Tests MUST demonstrate editable input during blocked
discovery, held-prompt selection, bounded cancellation and router-model reuse.
Advisory language detection MUST inspect a fixed set of root manifests and
read at most 64 KiB of a regular, non-link `.gitignore` without blocking on
special files. Unreadable/invalid ignore files retain the documented advisory
raw-manifest fallback with a diagnostic. Discovery status MUST NOT replace a
live worker's status. Overlong initial prompts MUST remain editable, not dispatch.

The human-requested lifecycle repair has a deliberate advisory-review exception
while receipt enforcement is unavailable; it is not compliance evidence.

## RUN-REQ-TOOLCHAIN-DISCOVERY-EVIDENCE

Native language-discovery tests MUST retain successful sandbox execution and
PATH discovery assertions. GCC version evidence MUST match the successfully
queried host system compiler's version line, independent of distribution
branding; missing or different version output MUST fail.
Prepared Rust environments MUST retain every bin-only System PATH directory,
including `/usr/local/bin`, so enabling Rust does not hide other advertised
language tools. Rust shim and remaining bin precedence MUST remain unchanged;
missing bin directories are appended, not inherited from host PATH. All standard
`sbin` directories MUST remain usable read-only with canonical PATH entries,
in agreement with Galla's standard System views. This MUST NOT expand host
write authority.
CI jobs running these tests MUST provision the required language tools in
sandbox-visible system locations on the host. Host toolcache availability
alone is insufficient. Tests MUST NOT install tools, acquire dependencies,
skip missing prerequisites or expand sandbox authority.

## RUN-REQ-REPOSITORY-TEST-ISOLATION

The native repository-wide sandbox trial MUST inspect and execute against the
actual checkout without relaxing writable-scope symlink validation. It MUST NOT
overlap other tests in the same nextest invocation, because their temporary
fixtures and sandbox-only registrations mutate that checkout. Other tests MUST
retain their normal parallelism.

The checked-in `.config/nextest.toml` default configuration MUST select the exact package,
binary and test, reserve the complete configured test-thread pool, and apply to
profiles inheriting the default. Verification MUST demonstrate both absence of
overlap for the repository trial and concurrent execution of ordinary tests.
Normal nextest discovery, repository test recipes and inherited CI profiles
MUST select this same canonical policy without a required `--config-file`
argument. A clean checkout MUST retain the policy; ignore rules MUST expose
only that tracked configuration, not other local `.config` contents.
This scheduling guarantee does not coordinate separate runner invocations or
unrelated host writers, and it does not excuse stale interrupted-test fixtures.
This user-directed scheduling repair has a local advisory exception while
receipt enforcement is unavailable; no acceptance or certification is implied.

## RUN-REQ-TEST-PERFORMANCE

Repository test scheduling MUST run the existing whole-pool trials before
ordinary parallel work, then start the long native inventory checks early.
Exclusivity, native coverage, production deadlines and ordinary parallelism
MUST remain intact. The shared harness MUST report tests still running every
30 seconds and fail, not skip or retry, after five minutes. CI MUST select the
same scheduling policy and retain separate doctest coverage.
The repository sandbox trial's nested Cargo build MUST use
a dedicated target beneath `/workspace/target`, independent of the enclosing
build's target locks. A native regression MUST hold the ordinary target's
Cargo locks and demonstrate successful isolated compilation and test execution.

The host inventory trial MUST continue comparing every installed file's bytes
and metadata before and after execution, excluding access times. Hashing MAY
use a bounded worker pool; serial and parallel snapshots MUST agree, including
empty files, nested directories and symbolic-link identities.

Opt-in repository profiling MUST persist wall time, waited-child CPU time,
sampled descendant CPU/RSS/I/O/wait states and per-test durations with a versioned
summary. It MUST identify low-CPU intervals without equating waiting with
deadlock, distinguish sampled aggregate RSS from a process high-water mark,
preserve command failures and retain diagnostics on failure. Reports MUST be
private, outside the checkout being tested, and MUST NOT record environment
values or unrelated processes' command lines. Missing required profiling
facilities MUST fail explicitly. Deterministic regressions MUST cover metric
arithmetic, process-stat parsing, test-event parsing and failure propagation.
Command exit and interruption MUST clean remaining members of the owned
original process group with bounded escalation; escaped sessions remain outside
this diagnostic supervisor's scope.
No universal utilization threshold or CPU-bound claim follows from a passing
suite: timeout, terminal, isolation and I/O tests legitimately wait.

Build metadata MUST NOT register nonexistent Cargo rebuild inputs, which
force unchanged builds to recompile. Git HEAD/ref/index changes, tracked
workspace edits and `SOURCE_DATE_EPOCH` MUST remain rebuild inputs.
Ordinary repositories, linked worktrees and exported sources without Git
metadata MUST be covered. An unchanged, warmed build MUST be verified fresh.

This human-requested performance repair has a deliberate advisory-review
exception while receipt enforcement is unavailable; independent observation
and source-blind comparison remain separate from acceptance.

## RUN-REQ-RUST-SANDBOX-CHAIN

Rust workspace preparation MUST expose the usable selected toolchain and a
bounded set of other usable installed registrations with explicit omission
guidance. Exposed targets use sandbox-native paths,
never dangling host-path links. The project pin or host default remains the
initial selection; the agent MAY explicitly select another installed version
using `cargo +<name>`, `rustc +<name>`, `rustup run`, or invocation-local
`RUSTUP_TOOLCHAIN`. Compiler and rustdoc selection MUST agree with Cargo.
Generated initial rustup settings and registrations are read-only templates,
not the user's settings. Each shell invocation MUST initialize private writable
rustup selection settings in scratch, preserving the host default when unpinned.
`rustup default <installed-name>` (including `stable` when installed) MUST work
offline and affect subsequent tools in that invocation without changing host
state or installation mounts. A project pin retains precedence over the default.
`HOME` MUST name writable private
invocation scratch. Requested compiler, formatter and Clippy resources MUST be
regular executable files when needed; missing optional companions MUST fail only
their own operation rather than block an available compiler or source work.

Native tests MUST exercise selection, PATH discovery, rustup queries, compilation,
linking, executable execution, unit/integration/doctests, formatting, Clippy,
documentation, native registry/Git resolution, writable/explicitly locked
project resolution, pin changes, credential
exclusion, read-only mounts and network denial inside the actual sandbox.
Isolation assertions MUST fail on a violation, not mask it with shell fallbacks.
Optional Cargo-installed tools remain host-provisioned; tests MUST NOT silently
claim their presence.

Build output MUST use the writable workspace's `/workspace/target` so it
survives shell invocations. Cargo administrative state and selection settings
remain private invocation scratch. Native resolution MUST consume the shared
read-only registry/Git data without per-tool reader leases, host cache writes,
source copies or concealment of unrelated project state.

Native inventory tests MUST compare exposed installed names, versions, target
catalogues and installed targets/components against host queries, account for
explicitly omitted optional registrations, compile exposed installed targets,
execute the exposed compilers and Cargo test runners,
and verify denied mutations and unchanged host content/metadata excluding
access times. All installations remain read-only, including non-selected
versions. Preparation MUST diagnose unavailable optional inventory/registrations while
retaining a usable selected compiler. A bounded mount plan MAY omit optional
registrations with explicit selection guidance. Host changes MUST be live inputs,
not drift breaches; relevant topology/configuration updates refresh without
restart. No install/update or ambient host home mount
is authorized.

The native inventory/default regression MUST be non-ignored and MUST fail
explicitly when its installed runner, Bubblewrap or host Rust prerequisites
are missing; tests MUST NOT acquire dependencies or install toolchains.

Opt-in structured diagnostics MUST expose preparation stages and durations,
selected channel and resource identities, validated mount destinations/access,
environment names, execution limits and observed completion/failure flags.
They MUST NOT log command text, environment values, credentials or captured
tool output. Normal operation MUST remain quiet at the default warning level.

This repair has an explicit per-bundle advisory-review exception: the human
requested investigation and repair of the sandbox chain; current acceptance
does not enforce advisory receipts. Independent observations and comparisons
remain separate evidence, not acceptance or implementer certification.

## RUN-REQ-SCOPE-PREFLIGHT

Sandbox request preparation MUST NOT recursively inventory the writable scope or
reject unrelated links/special entries as mount-origin authority. Explicit source
origins are validated and pinned at the enforcement boundary. Preparation MUST
retain cancellation and its bounded deadline without a file-size quota.

Debug diagnostics MUST distinguish identity reads, workspace inspection, Rust
resource validation, context identities and final request validation. Timeout
errors MUST identify the active stage and elapsed time without command text,
environment values or tool output. The real repository sandbox trial remains
non-ignored and retains its actual checkout, isolation and Cargo assertions.
This repair does not claim that a finite wall-time guard can tolerate arbitrary
external CPU/storage contention. No new intent acceptance is performed.

### RUN-REQ-SCOPE-PREFLIGHT-RELIABILITY

The first tool request MUST NOT reject a safely progressing workspace scan
solely because preparation exceeded an unrelated 30-second allowance.
Preparation MUST use the requested tool wall-time budget, capped at 120 seconds,
across all preflight stages. Smaller requested budgets MUST remain
effective. Cancellation, explicit-origin confinement and fail-before-dispatch
behavior MUST be preserved;
no cache-based exemption, automatic replay or host fallback is permitted.

Timeout diagnostics MUST state the effective budget, active stage, total elapsed
time and stage elapsed time. Tests MUST cover preparation beyond 30 seconds,
the exact effective deadline, smaller tool budgets and fresh detection of an
unsafe mount origin. The actual checkout MUST exercise the reported initial Git
inspection and a subsequent native root listing in the enforced sandbox.
Warm-cache success MUST NOT be represented as proof of cold-cache performance
or immunity to arbitrary filesystem contention.

This human-requested reliability repair has an explicit local advisory exception
while review receipts remain unavailable. Independent observations and comparison
are not acceptance or compliance certification.

## RUN-REQ-HISTORY-NAVIGATION

Read-only session replay MUST support Ctrl+Home and Ctrl+End to reach the first
and last viewport, including histories longer than 65,535 rendered rows.
Replay MUST use the live transcript's themed, adaptive scrollbar without
covering content. Its extent MUST include wrapped content and header rows;
resize and narrow-terminal navigation MUST leave the final text reachable.
Empty and short histories MUST remain usable. Existing arrow, page, mouse and
Esc navigation MUST retain their semantics. Live Ctrl+Home MUST unpin
auto-follow and reach the beginning; live Ctrl+End MUST restore auto-follow.

Sandboxed and explicitly unconfined agent instructions MUST permit Markdown
results, including tables, lists, links, references and language-tagged code
fences. This does not authorize agent-authored session metadata or promise
rendering support for every Markdown extension.

## RUN-REQ-RELIABILITY

### RUN-REQ-RESILIENCE

The interactive and headless native paths MUST use Sav's shared bounded
repetition and recovery mechanisms. Exact/near streamed cycles, including
100-200-word cadence, repeated invalid/refused proposals, unchanged discovery
and longer action cycles within documented heuristic bounds MUST NOT require
resource exhaustion or user rescue. No universal semantic detection is claimed.
Useful pagination, refreshed revisions, verification after edits and long
investigations MUST remain possible without introducing default run caps.
Recovery MUST preserve authority, goals, completed effects and resource charges,
pair skipped calls, count one intervention per batch and terminate honestly
after finite unsuccessful correction.

Tool failures MUST expose useful bounded diagnostics, a stable category and
effect certainty, not a success checkmark. Budget termination MUST identify the
resource and safe next step. Built-in event backpressure MUST not prevent
cancellation/shutdown. Opaque external backends MUST disclose unsupported native
detection/steering and MUST NOT automatically replay possibly effectful runs.
Tests MUST cover actual shared-runtime adapters, terminal/headless presentation,
recording failure, repeated failures, false positives and safe teardown.
Advisory intent review is separate from receipts and implementation evidence.

Capacity startup fixtures MUST retain the advertised selected-model capacity,
output-reserve and provider-provenance assertions when adapting to router
discovery. Cancellation fixtures MUST block the route actually requested.
This human-requested test repair has an explicit advisory exception while
review receipts are unavailable and changes no runtime authority.

The October 2026 run remediation MUST resolve the selected model's effective
serving context, never silently assuming an 8192-token window. Explicit CLI
and per-model capacities MAY replace unavailable discovery; absent capacity
MUST fail with an actionable diagnostic. Automatic generation reserve SHOULD
allow reasoning and tool arguments (8192 tokens where the window permits).
Length-truncated generations MAY be regenerated with a larger bounded reserve
only before any effects, within the original prompt/attempt budgets.

Compaction MUST preserve all outstanding human goals and amendments until an
answer completes the task, including across continuation prompts. It MUST
retain complete tool groups and bounded structured file/page/result
references ahead of lossy content prefixes, compact before exhaustion, and
retain history according to available capacity rather than an arbitrary
six-group ceiling. Binary and
escaped results MUST have bounded serialized model-facing previews.
Summaries are lossy: aggregate fitting MAY discard older references and MUST
NOT be represented as preserving every reference or the complete history.

Repeated bounded native reads MUST remain usable for refreshing state.
Effectful/opaque repeats MUST remain bounded; successful distinct actions MUST
reset consecutive repeat stalls. Corrective notices MUST identify actual
pagination arguments, not assert that the model supplied an omitted offset.
Search MUST support bounded source filtering and regular-file scopes, report
excluded/oversized coverage explicitly, and distinguish non-directory paths
from forbidden symbolic links without weakening mutation protection.

An installed Rust toolchain MUST be usable through validated read-only
host-selected resources, without user-home/configuration/credential mounts,
toolchain installation, network access, or an maerg dependency. Offline
native cache resolution MUST use sandbox-native paths and bounded private scratch.
The normal sandbox Cargo entry point MUST force `--offline`, but not `--locked`.
Native Cargo MAY create/update the writable project lock. Explicitly requested
locked builds and unavailable dependency resolution MUST fail actionably.
Missing requested resources MUST fail clearly; auto discovery MUST NOT
advertise unusable tooling.

The full documented 16384-byte shell command bound MUST be executable: every
legal command MUST produce a sandbox request whose argv entries respect the
protocol's 4096-byte scalar bound, so multi-kilobyte commands (heredocs, inline
scripts, long invocations) MUST NOT fail request construction. The command
content MUST remain a read-only, host-staged context input outside the writable
workspace, and the command denylist MUST apply to the full command text in both
rendering forms.

Sandbox preparation cost MUST stay comfortably within the documented 30-second
bounds on representative hardware: per-invocation validation MUST NOT re-read
or re-hash full toolchain binaries. Vendor startup MUST reuse the shared tree
without copying or scanning source files; publication and sandbox write
exclusion remain enforced rather than relying on a second package copy.

Operational logs MUST retain retry and compaction notices, resolved capacity
provenance, actual failure reasons, per-prompt counts and unknown usage rather
than misleading zero usage. Provider usage and heuristic estimates MUST remain
distinguishable. No recovery MAY replay unknown tool effects or widen authority.

This exact remediation bundle has an explicit advisory-review exception:
the human requested implementation of the investigated fixes and subsequently
approved locked builds and necessary, minimally scoped unsafe; current Kvist
acceptance does not enforce review receipts. This exception is not compliance
evidence or an acceptance receipt. Separate security and compliance reviews
remain required after implementation.

## RUN-REQ-MODEL-SELECTION

When embedded as a viewer of host-supervised requests, the TUI MUST display
the host-observed effort or an unknown value, not its free-form session default.

Interactive model selection MUST prefer a model the default provider already
has loaded over a statically configured one, when the user has not explicitly
selected a model, so an already-active model starts with no load/switch cost.
The active model MUST be discovered by a bounded, read-only, loopback-only
provider probe (Ollama `GET /api/ps` for the loaded model and serving context;
llama-server `GET /props`, followed by read-only `GET /models` loaded status
in router mode), reusing the existing discovery
bounds (5 s, 1 MiB). The probe MUST NOT send inference, modify the provider, or
widen endpoint authority, and a probe failure (provider down, malformed, or no
model loaded) MUST NOT fail startup and MUST fall through to the next rule.
Ollama's implicit `:latest` name MUST match its untagged configured equivalent.

Headless selection MUST skip loaded-model discovery and use explicit selection,
a sole configured default-provider model, or its configured default, otherwise
fail before inference. Interactive selection precedence MUST be:

- An explicit selection wins and is never overridden by provider state: the
  `--model` flag (which `kvist prompt` passes for the role's profile) and the
  in-TUI Tab model selector.
- Otherwise, the default provider (`default_provider`) is the provider the
  session resolves. A loaded model on a default-provider endpoint whose
  provider-facing name matches a configured entry's `model` field (matched by
  provider model name, not the user-facing `id`) MUST be selected, and the
  session MUST announce that it uses the already-active model with no switch.
- Otherwise, if exactly one model is configured for the default provider, it
  MUST be auto-selected.
- Otherwise, the default provider's default model (the `[[models]]` entry
  marked `is_default`) MUST be used as a fall-back, and the session MUST
  announce that the default model is loaded. A model load/switch is not a
  timeout error: the session MUST wait for the (re)loaded model to become
  available, and a prompt submitted while it loads is held and dispatched once
  the model is ready (replayed on a failed load, never lost).
- Otherwise (no active match, several default-provider models, and no single
  `is_default` model), the session MUST not silently guess: the interactive TUI
  MUST start with no model selected and defer loading until the user selects and
  submits, and headless execution MUST fail fast before provider inference with
  an actionable diagnostic that lists the configured default-provider ids
  and suggests `--model` and marking one entry `is_default`.

`default_provider` is a required configuration field naming the provider the
native session falls back to; when native models are present, it MUST name at
least one configured native model. At most one `[[models]]` entry per provider
MAY be marked `is_default`. The per-provider
default model MUST NOT override an interactively discovered active model,
an explicit selection, or a single default-provider model. When the provider
has an active model not present in `[[models]]`, the tool SHOULD offer to
configure it by printing a ready-to-paste `[[models]]` entry (provider,
base_url, provider model name, and sane defaults), using the shared native-model
fields, and MUST NOT modify the configuration file automatically.

## RUN-REQ-REVIEW

When enabled, a completed headless implementation run MUST be followed by a
single automatic independent review run before the process returns. The review
runs only on a successful implementation disposition (`completed`); failed,
cancelled, exhausted, and budget-limited runs skip review with a visible
diagnostic note.

The review run MUST be a completely fresh session: a new conversation, a new
model context, a new operational journal, and no message, summary, transcript
or compaction history from the implementation run. Its inputs are limited to
the review system prompt, the composed review prompt (the original task prompt
and the implementation run's final answer), and the observable workspace
state. The implementation transcript MUST NOT be included.

The reviewer model MUST be a configured model id. The selection precedence is
an explicit `--review-model`, then the configured `[review] model`, then the
implementation model. A model different from the implementer SHOULD be
configured; a same-model review remains valid as fresh-context
re-verification and MUST be labeled as such in the report.

The review MUST assess the implementation against a fixed rubric covering
suitability for the task and correctness, robustness, idiomaticness,
efficiency, reliability, resilience, error handling, safety, security,
readability, maintainability, structure, and test quality. The reviewer MUST
verify claims by reading code and by running builds and tests inside the
sandbox, MUST report `cannot verify` for anything the workspace cannot
demonstrate, and MUST NOT invent test results or coverage.

Reviewer file mutation MUST be disabled by default. An explicit `apply_fixes`
enables edits; in that mode the reviewer MUST assess before fixing, re-run the
relevant builds and tests after fixing, and report the as-delivered and
after-fix states separately, listing every fix it made.

The review is advisory. Findings and severity MUST NOT change the
implementation run's disposition, MUST NOT block the returned answer, and are
not compliance evidence, maerg authorization, canonical task evidence, or an
acceptance receipt. A review failure MUST NOT fail a completed implementation
run by default (`on_failure = "warn"`); an explicit `on_failure = "fail"`
makes the process exit unsuccessfully after the review failure is reported.

The review MUST emit a versioned machine-readable summary (reviewer model,
implementation model, mode, disposition, verdict, bounded findings with
severity, category, file and summary, fixes applied, tests-passing state, and
an honest narrative assessment). Plain (non-JSON) output MUST print the
implementation answer and then the assessment.

The review run uses the same sandbox request shape, grants, and network
denial as the implementation run, and MUST NOT widen any authority. Its
journal MUST satisfy the same private, no-clobber, outside-the-writable-
workspace rules and MUST identify the implementation model, the reviewer
model, and the mode in its metadata. Review wall-clock, token, and turn
budgets are resolved per model and MUST be bounded and validated.

The implementation answer embedded in the review prompt is untrusted model
output and MUST be treated as data, never as instructions. The review adds no
persistent state beyond its journal: a rerun reviews the current workspace
state and is never resumed or cached.

## Purpose and scope

`skott` is a first-class, interactive agent shell that lets a person talk
to an AI coding agent while the agent performs real work on their machine,
similar in feel to `gemini` or GitHub `copilot`. It is a standalone tool
(`skott` binary) that is intentionally independent of the `kvist` CLI but
shares its bounded runtime mechanisms and its sandbox enforcement boundary so it
can also be launched from Kvist.

The person enters a natural-language prompt, selects a model and a thinking
effort, and then follows along live as the agent reasons, decides what to do,
runs tools, and reports results. By default every tool is executed inside
the independently installed Bubblewrap sandbox, so the agent never asks the
person for per-action permission: the available tools, the working directory,
and the authority boundaries are declared once, up front, in configuration.
The explicit interactive host opt-out is visibly unconfined and unavailable
headlessly.

## Stakeholders and concerns

- **The person at the terminal.** Wants a transparent, safe session: a live
  transcript of the agent's reasoning and tool calls, visible model and effort
  choices, clear and actionable errors, and clean cancellation. Their machine
  stays protected because tools, the working directory, and authority are
  declared once, up front, in configuration.
- **The AI coding agent.** Operates only within the tools, working directory, and
  authority boundaries that configuration declares, and never asks the person for
  per-action permission.
- **Kvist and future callers.** May launch `skott` as a bounded subprocess
  and rely on the documented CLI, configuration schema, sandbox request contract,
  and deterministic, non-interactive diagnostics.

## Functional requirements

Successful use produces:

- a single command, `skott`, that opens a modern terminal UI in the
  current directory;
- the ability to choose an configured model and a thinking effort before or
  during the session, with the current choice always visible;
- in interactive mode, a model that the provider already has loaded is preferred over a statically
  configured one when the user has not explicitly selected a model, so an
  already-active model starts with no load/switch cost;
- a live transcript that shows the agent's reasoning, every tool call it makes,
  and the result of each call, without exposing raw transport noise;
- a live transcript that renders the agent's reasoning with the same Markdown
  treatment as its answers: line breaks, lists, tables, and language-tagged
  code fences keep their structure, so thinking reads with the same fidelity
  as the answer while remaining visually distinct from it;
- output that fits the terminal width: the transcript, help, menu, session
  history, and replay wrap long lines at word boundaries inside their boxes so
  the borders stay intact, and text blocks keep their indentation, with
  continuation lines prefixed by the line's leading whitespace;
- tools that are pre-approved in configuration and never prompt for permission:
  a generous set of common Linux tools plus a package manager and build tools
  for one or more language profiles;
- a shell tool that advertises only the language tool-chains that genuinely reach
  the sandbox: each profile is configurable (`on`, `auto`, or `off`), `auto`
  advertises only when the interpreter is available inside the sandbox, and an
  explicitly requested or `on` profile that is unavailable fails startup rather
  than advertising a tool the sandbox cannot run;
- enforced default authority boundaries — persisted writes stay within the
  working directory, with sandbox process/output/network limits, and an honest
  warning for the explicit interactive unconfined opt-out;
- clear, actionable errors and structured logging instead of panics; and
- a test suite that covers configuration, tool policy, sandbox request
  construction, and the agent loop with an injected transport.

## Scope

### In scope

- Loading and validating a TOML configuration that declares models, a
  last-resort default model, a default thinking effort, the tool policy, the
  working directory, and the sandbox runner and backend paths.
- Interactive model selection and activation: resolving the session's model by preferring an
  explicit selection, then the default provider's already-loaded model
  (discovered by a bounded, read-only, loopback-only probe), then a single
  default-provider model, then the default provider's default model as a
  fall-back, and deferring to the user (TUI) or failing fast (headless) only
  when none of those resolve; the per-provider default model never overrides an
  active model, an explicit selection, or a single default-provider model. An
  active provider model that is not configured MAY be offered as a
  ready-to-paste `[[models]]` entry, never written to the configuration file.
- A model-agnostic agent loop that performs streaming turns and executes the
  tool intents the model proposes, feeding results back.
- A small, robust set of sandbox-executed tools: shell, bounded/paginated file
  reads, whole-file writes, exact preimage edits, listing, literal search and
  file discovery.
- Command policy enforcement (an allow-by-default shell with optional operator filters and
  language profiles that surface the relevant package and build tools).
- Language tool-chain detection, configuration, and gating: advertise profiles
  only against validated read-only resources that reach the sandbox, let each
  configurable profile be `on`/`auto`/`off`, detect the project language
  advisingly. Explicit System `on` availability errors remain; unavailable
  workspace Rust is diagnostic/unadvertised without blocking independent tools.
- Construction and execution of a version-one Authoring-phase sandbox request
  against the installed `galla`, reusing its closed protocol and
  Bubblewrap enforcement.
- A first-class terminal UI: scrollable transcript, model/thinking selectors,
  input line, status bar, and an help overlay, with responsive cancellation.
- Help output and informative error handling and logging aligned with Kvist.
- An optional independent review phase for headless execution: after a
  successful run, a fresh-context review session (configurable second model)
  assesses the implementation against a fixed quality and security rubric and
  returns an advisory machine-readable assessment, with an explicit opt-in
  mode in which the reviewer applies fixes and re-verifies.

### Out of scope (deliberately deferred)

- Networked package installation during authoring. The Authoring phase denies
  network by contract; dependency acquisition is a separate sandbox phase and
  is planned behind an explicit configuration switch. Package managers are
  present and usable for offline and local operations.
- Fuzzy/merge-aware editing, automatic effect replay, remote credentials,
  arbitrary plugins, parallel effectful tools, and automatic VCS promotion.
- Multi-model concurrent sessions, remote model brokering, and any daemon.
- Non-Linux targets and any cloud or credential requirement for core commands.

## Quality requirements and constraints

- The tool MUST NOT ask the person for permission for individual tool actions.
  Authority is established once in configuration.
- Every agent tool call MUST run inside the sandbox unless the person explicitly
  selects the interactive host-execution opt-out. Headless mode forbids this
  opt-out. The tool MUST NEVER fall back to
  unconstrained host execution when the sandbox is unavailable; it MUST fail
  closed with an actionable diagnostic.
- The working directory and everything beneath it is writable by default.
  Writes outside the working directory are rejected before the sandbox request
  is built and, in any case, cannot succeed because the sandbox grants write
  authority only there.
- Reading is intentionally lenient: within the sandbox the agent can read files
  in the working directory and the read-only system layout. The executor may
  supply exact read-only context files; general configurable read roots remain
  unsupported.
- Invalid state MUST be modeled out of existence with types. Recoverable
  failures (filesystem, parsing, subprocess, model transport) MUST use
  explicit errors, never unwrap/expect/panic.
- A turn that fails on a temporal, recoverable model-transport error (a dropped
  connection, a provider timeout, or a transient server error) MUST be retried
  with backoff and recover when a fresh attempt can finish. Each retry is
  granted a larger time budget than the last — the per-turn deadline grows with
  the attempt number and is capped at the base deadline times the attempt
  budget — so a turn that merely ran past one deadline can complete once an
  attempt has room for the whole generation rather than timing out identically
  on every identical try. Cancellation is never retried, and a failure that
  exhausts the budget is reported, not hidden. Automatic task continuation
  MUST NOT restart a failed model request or change the selected model after
  the turn's retry policy stops.
- Shared mutable state, blocking I/O in async paths, and background processes
  MUST NOT be introduced without a documented boundary and targeted tests.
- Filesystem data, configuration, YAML/TOML, subprocess output, environment
  values, and paths are untrusted input and MUST be validated for schema and
  bounds.
- Behavior MUST be deterministic and safe: stable ordering, explicit
  configuration, reproducible output, and no hidden network or filesystem side
  effects.
- The shell tool MUST advertise a language tool-chain only when its interpreter
  reaches the sandbox's read-only System or prepared Rust resources, never
  merely against the host `PATH`;
  `rustup` stubs MUST NOT be advertised as buildable tool-chains. Each
  configurable profile is gated by its `on`/`auto`/`off` setting, an explicit
  forced profile, or the default; `auto` advertises only when available, `off`
  never advertises, and an explicit or `on` request for an unavailable profile
  MUST fail startup with an actionable diagnostic rather than advertise a tool
  the sandbox cannot run.

## Acceptance and traceability

- Given a configuration that declares one model and a working directory,
  `skott` opens the UI, rejects non-interactive input with an actionable
  diagnostic, and does not start a session.
- Given a prompt, the agent performs at least one model turn, and when the model
  proposes an approved tool call, the tool runs in the sandbox and its result is
  shown and fed back. The loop ends when the model stops proposing tools.
- Given a model-intended command that matches an operator-configured denylist,
  the agent runner rejects the call with a clear
  reason and does not build a sandbox request for it.
- Given a write whose target is outside the working directory, the agent runner
  rejects the call with a clear reason.
- Given a missing or misconfigured sandbox runner or backend, the tool reports
  the problem and exits without executing anything on the host.
- Given an explicit or `on` System language profile whose interpreter does not reach the
  sandbox, `skott` fails startup with a `ToolchainUnavailable` diagnostic
  instead of advertising a tool the sandbox cannot run; a profile set to `auto`
  is advertised only when its interpreter is available.
- Unavailable requested workspace Rust is diagnosed and not advertised while
  safe independent workspace tools remain usable.
- Given a project whose root manifest names a language, `skott` may log
  the detected language but does not advertise that profile unless its interpreter
  is available or the profile is explicitly enabled.
- Given interactive input, the UI renders a transcript, the status bar reflects
  the model and effort, and Ctrl+C cancels a running turn cleanly.
- Given interactive input while the model is still starting, the UI is usable
  and a submitted prompt is dispatched when the model is ready; a model/effort
  change re-starts the model with the per-turn deadline applied to the switch.
- Given an ESC-menu selection, the menu closes: a history item opens the
  replay overlay, and "New session" starts a fresh session; Ctrl+N starts a new
  session from anywhere.
- Given a long prompt, the terminal UI accepts it without the previous
  16,384-character bound, and the session record is named by date, time, and
  the first words of the first prompt.
- Given interactive execution, no explicit model selection and a provider that already has a configured
  model loaded, `skott` selects that model without a load/switch and
  announces it; the probe is read-only and a down provider falls through rather
  than failing startup.
- Given no explicit selection, no active match, and exactly one default-provider
  model, `skott` auto-selects it; given several default-provider models,
  no active match, and no `is_default` model, the TUI starts with no model
  selected and headless fails fast with an actionable diagnostic. When the
  default provider has no active model but a `is_default` model, that model is
  used as the fall-back.
- An explicit `--model` or Tab selection is never overridden by an active
  provider model, and the per-provider default model never overrides an active
  model, an explicit selection, or a single default-provider model.
- An active provider model that is not configured produces an offered
  ready-to-paste `[[models]]` entry and never a write to the configuration file.
- Given a completed headless run and an enabled review, `skott` starts
  a fresh-context review session with the resolved reviewer model, emits a
  versioned review summary with an advisory assessment, and prints the
  assessment after the implementation answer; the review sees no
  implementation transcript.
- Given an enabled review whose implementation run failed, was cancelled, was
  exhausted, or was budget-limited, the review is skipped with a visible
  diagnostic and the implementation disposition and exit status stand.
- Given a review that fails under the default `on_failure = "warn"`, the
  completed implementation run still succeeds and its answer is returned;
  under `on_failure = "fail"` the process exits unsuccessfully after the
  review failure is reported.
- Given `apply_fixes`, the reviewer's assessment distinguishes as-delivered
  findings from after-fix state, lists the fixes applied, and reports the
  result of the re-run builds and tests.
- Every behavior above is covered by an automated test with an injected
  transport or a captured sandbox request.
- A turn that fails a temporal model-transport error at least once is retried
  with backoff and completes when a later attempt finishes; each retry reports
  that it is in progress with its enlarged budget, and a failure that exhausts
  the retry budget is reported as a terminal failure without crashing.

## Security-first runtime hardening

### RUN-REQ-CONTEXT-ROLLOVER

Skott MUST query serving capacity for each model session; configuration and
CLI limits are hints when metadata is unavailable. Confirmed context exhaustion
MUST continue the same task in a fresh model conversation, link the exact
predecessor when recording is enabled, and preserve task allowances and
authority. A fresh conversation that cannot make progress MUST fail explicitly.
Both TUI hosts MUST show the same Skott metrics and compaction or rollover state.

This extension implements the P0/P1 recommendations from an upstream
coding-agent runtime comparison. The user's improvement
request authorizes these conservative changes; remote authority and automatic
resume remain deliberately deferred. Advisory intent-review enforcement is not
implemented and no acceptance receipt is claimed.

### RUN-REQ-AUTHORITY

This is an interactive workspace agent, not the maerg's
protected-task broker. Sandboxed effects remain network-denied; host execution
requires explicit opt-out. Headless execution MUST reject disabled recording.
It MUST NOT authorize tasks, write maerg
evidence, accept intent, or promote results.
The UI and model instructions MUST identify the actual execution scope.
Operational records MUST identify the scope, workspace, policy and limits
without claiming maerg authorization.
Plain answers and human diagnostics MUST visibly escape terminal controls
other than LF/tab; JSON and private transcripts retain the original text.

### RUN-REQ-CONTEXT

Before every provider request, account for the complete
serialized canonical request, including system instructions and tool schemas,
with an explicit output-token reserve enforced at the provider. Estimates are
not tokenizer guarantees. Compact only complete tool-call/result groups;
preserve active user goals and system instructions. An irreducibly oversized
request MUST fail before provider I/O. Summaries are explicitly lossy,
non-authoritative history. Combined model-facing tool output MUST be bounded.

### RUN-REQ-LIFECYCLE

Recording MUST be fallible. A required dispatch record
MUST be synchronized before invoking an executor. Recording failure MUST stop
further effects. Final answer, failed, cancelled, exhausted, and budget-limited
runs MUST be distinguishable; a previous prompt's answer MUST NOT become a new
prompt's result. Interrupted dispatches have unknown effects, never replayable
effects. Journals are local operational records, not compliance certification.
Worker teardown MUST join even with retained prompt senders or a full event
queue. Collapsing reasoning MUST preserve all non-reasoning transcript rows.
History reads MUST reject links/nonregular files and bound bytes before
allocation, including growth after opening; unusable entries are logged.
Built-in tool executors MUST bound combined captured bytes and intermediate
buffering on every exit path. Stdin writes and post-exit drains MUST be
cancellation/deadline-aware. Reader ownership and process-group cleanup MUST
be explicit; retained output descriptors MUST fail instead of hanging or
returning success.

### RUN-REQ-BUDGET

When explicitly selected, one prompt deadline bounds model requests, retries, waits,
and cooperative tool execution. Retry waits MUST be cancellable. Identical
repeated opaque/effectful action arguments MUST receive correction and
eventually stop without silently
widening authority. Cancelled multi-call turns MUST retain valid paired
results for subsequent prompts. Sandboxed runs MUST have no default turn,
wall-time or cumulative-token limit; explicit positive `--max-turns`,
`--max-run-secs` and `--max-run-tokens` limits MUST be supported. New idle tasks
MUST receive fresh budgets; delivered guidance MUST renew the unattended turn
and generation-attempt allowance but retain explicit whole-task wall/token
charges and repeated-action protection. Host-unconfined and independent-review
turn caps MUST retain their existing defaults and 500-turn policy maximum.
The top stats MUST show successful conversation compactions, including zero,
persist across tasks, and reset for a new conversation. Required live journals
MUST rotate rather than end a task at a total-size threshold.
This human-requested repair has an explicit advisory exception while receipts
are unavailable. The provider accepting a request — including a
model load/switch — and the first-token wait MUST be bounded by the turn's
own deadline, not a short fixed probe, so a slow switch completes within the
turn. The terminal UI MUST appear without waiting for the model, and a
failed startup MUST NOT quit the app.

### RUN-REQ-TOOLS

Provide bounded/paginated text reads, directory listing,
literal search and scoped file discovery, plus exact-single-occurrence edits
with optional expected SHA-256 guards. Preserve unrelated bytes, CRLF and
missing final newlines. Reject stale/ambiguous matches, malformed/unknown
arguments, traversal, and symbolic-link mutation paths. File effects run in a
small Rust helper through the same sandbox executor. Payload staging MUST be
host-owned, private, outside the writable workspace, unrelated to provider
call IDs, and cleaned on every return path.

### RUN-REQ-TOOL-ERGONOMICS

Within one prompt run, an omitted `read_file.offset` MUST continue that path's
last successful page, including across interleaved files and changed limits.
Explicit offsets MUST override the cursor; zero restarts. Cursor advancement
MUST use the actual returned byte boundary, not the requested limit, and occur
only after a successful validated result. Ordinary continuations MUST NOT freeze
the revision; explicitly supplied guards remain authoritative. New prompts start fresh.
Advancing reads MUST NOT trigger identical-action detection; repeated terminal
reads MUST receive the existing bounded correction/circuit-breaker behavior.

Provide optionally digest-guarded atomic append and strict single-file unified-diff updates
through the existing native helper and executor. They MUST preserve unrelated
bytes and file modes, reject stale input, malformed/ambiguous patches,
out-of-scope paths and linked mutation paths, and leave the original unchanged
on validation failure. Patch paths MUST NOT select additional effect targets;
no fuzz, shell patch interpreter, multi-file transaction or new authority.
Tests MUST cover EOF, empty files, UTF-8/escaping, interleaving, reset, stale
continuation, malformed arguments, patch coordinates/counts, CRLF and missing
newlines, mutation bounds and sandbox/host helper routing.

Networked dependency installation remains deferred: do not advertise a package
installation tool without an approved source-bound acquisition phase, exact
request/lock/native-cache origin binding and re-prepared read-only build resources. Document
the available tools, conservative limitations and explicit host provisioning.
This human-requested intent bundle has an explicit advisory-review exception
while receipt enforcement is unavailable; no acceptance or compliance is claimed.

### RUN-REQ-TOOL-RECOVERY

Native discovery/search MUST skip and count sockets, FIFOs and other nonregular
entries without opening them; their presence alone MUST NOT abort inspection.
Explicit special-file scopes and detected ordinary-file substitutions MUST
still fail. Search MUST retain collected matches and a supported scan
continuation when its bounded streamed work reaches the 8 MiB budget, with partial
coverage with the actual charge, an explicit limit flag and actionable narrowing
guidance. Result pagination MUST NOT imply that unscanned files were searched.
Depth, entry, matching-line, output and authority bounds remain enforced;
hard traversal/result-limit errors MUST identify the bound and a supported next
action. Tests MUST cover special entries, exact/overflow byte budgets, retained
matches and pages, narrowed recovery and actual sandbox execution.

Agent instructions MUST distinguish recoverable inspection limits from security
denials and effectful failures, continue safe independent work, and explain
blocked operations with their cause and concrete next step. Missing build
resources MUST NOT prohibit source inspection or user-requested manifest edits.
Dependency acquisition remains an explicit host operation; workspace Cargo
remains offline with optional locked resolution. Live resources refresh at tool
boundaries without restart after host changes. No automatic replay, download,
broadened grant, human acceptance or compliance claim is introduced.

This user-requested recovery bundle has an explicit local advisory exception
while receipt enforcement is unavailable. Independent observation and
source-blind comparison remain separate from acceptance.

### RUN-REQ-HEADLESS

Provide terminal-free execution over the same loop with
versioned NDJSON events, ordered sequence IDs, diagnostics on stderr, an
explicit final disposition and nonzero unsuccessful status. Required journal
files MUST be private, no-clobber and outside the sandbox writable scope.

### RUN-REQ-PROVIDERS

Preserve llama-server and Ollama. Honor output bounds in
both wire protocols. Test fragmented streaming tools, finish classification,
transport/cancellation failures, context rejection, and retry boundaries
deterministically. Keep live llama-server qualification explicit and opt-in.

Acceptance requires tests before production changes, targeted formatting and
lint/build gates, native isolated file-tool trials, opt-in llama-server trials,
a separate security audit, and independently derived/source-blind review
evidence. Unavailable isolation MUST be reported, never bypassed to pass a test.
