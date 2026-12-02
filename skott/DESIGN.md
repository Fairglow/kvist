<!-- kvist-design-version: 1 -->

# Skott — Design

## Native Cargo cache realization

The native-cache design follows ADR 0020.
Resolve the operator cache with shared `rust::cache::home`, observe it with
`view`, and take only approved present registry/Git directory origins. Reject
writable-scope overlap before granting origins. Missing/incomplete project locks
or source catalogue observations become operation-local diagnostics; native root
selection remains usable for installed/local tools.
Observe cache selector/root metadata in the existing cheap topology cache,
including absent roots, so later provisioning or replacement rebuilds grants.
Never scan package contents, use portable-export state as a native runtime gate
or hold vendor leases.

Initialize a private writable Cargo administrative home in sandbox scratch,
creating sandbox-only `registry`/`git` links to present fixed `/rust/cargo-*`
mounts. Workspace wrappers select native offline mode, without source
replacement or copied operator configuration.
The staged resources contain no host-targeting links. Native Cargo performs
source validation and reports missing sources. Wrappers use Sav's native workspace
mode and retain explicit installed tool selection.
The explicit dependency adapter calls `cache::sources` for canonical check
selection, `cache::admit` for required native Git/alternate admission, and
`cache::provision` for acquisition; shared backend owns cache mechanics.
Runtime performs no operator `.kvist` staging, locking, cleanup or configuration
rewriting. Explicit provisioning retains the provider's small native
operation/lock-bound receipt metadata; it does not create portable exports.

## Live workspace realization (ADR 0019)

This section replaces the older file-size/frozen-resource algorithms below.
Stream hashes, pages, literal matching and atomic mutations through bounded
buffers and same-directory temporary files. Result buffers remain bounded.
Ordinary read cursors follow current bytes; do not synthesize expected hashes.
Explicit preconditions protect requested mutations, not read-only resource
integrity. Preserve exact matching and detect lost-update conflicts as local
operation errors, never a global breach.

Installed resource content is live. Cache prepared mount topology, rebuilding
selection/registrations/cache roots only when their host metadata
changes; no recursive file inventory or content-drift gate. Present native
data roots are used without receipt/coherence/lease gates.
Missing package diagnostics come from the affected Cargo operation. Generate
Sav's workspace offline/unlocked wrapper, retaining the protected locked wrapper.
Skip recursive host writable-scope inspection: the child resolves links within
its enforced namespace. Retain non-writable helper/runner/backend origins.
Leave project Cargo configuration to Cargo within the writable namespace.
Do not import operator configuration, retarget directory sources or synthesize
a success-shaped/empty fallback resolver. Unusable native roots omit that extra
host grant, with explicit diagnostics; compiler/local operations remain usable.
Resolve bounded non-path registration names through trusted host registration
entries, canonicalizing linked roots and rejecting writable-scope overlap.
Cache failed Rust preparations with cheap topology observations too; retry
after relevant host changes rather than repeatedly blocking independent tools.

## Shared Rust dependencies

Dispatch standalone vendor operations before config discovery. Resolve the
explicit operation directory rather than loading another config's workspace.
Checks inspect `SourceAdmission`: return/enforce `Catalogue` without a process;
reject `NoLock` for this explicitly locked command; for `CargoOfflineRequired`,
disclose host metadata authority, resolve selected host Cargo and call shared
`admit` with offline/locked options and policy budgets. Do not trust
`recorded_lock_admission` as presence or mint a receipt during admission.
Provisioning resolves an
installed host Cargo outside the workspace, prints concise authority/scope
diagnostics and invokes the shared supervised backend once. No sandbox/model
loop opt-out or new writable agent tool is introduced.

Explicit provisioning/checks retain shared native-cache validation. Workspace
runtime uses live read-only registry/Git roots without receipt,
publication-fence or lock-binding readiness gates. Sav's Cargo/Clippy wrappers
use native offline sources and private administrative state, without default
crates.io overrides or generated source replacements. Leave malformed project
configuration to Cargo-local failure. Keep dependency-free/local builds usable
without receipt-derived paths. Missing packages remain actionable affected-build
diagnostics, with no automatic acquisition. Never rehash or copy a native source
tree. Portable directory exports remain separate explicit provider operations.

## Standalone bootstrap and root mapping

Dispatch explicit initialization before configuration discovery. A small
configuration-bootstrap module constructs a commented starter or resolves the
explicit shared native name using Sav's registry resolver. Serialize selected
values as TOML, retain the canonical absolute source registry path, and omit
workspace, sandbox and tool-policy overrides. No network or process probes are
needed. Use a private same-directory temporary file, synchronize it, publish
with no-clobber persistence and synchronize the parent. Fail with actionable
context; never overwrite existing destinations or fabricate a usable model.
Normal missing-config discovery and explicit absent-file reads share bootstrap
guidance. The starter explicitly distinguishes creation from provider setup.

Namespace mapping must special-case an empty relative suffix: `Path::join("")`
adds a trailing separator on Linux, which strict lexical validation rejects.
Keep the host root unchanged for this case; continue joining nonempty validated
suffixes and validating the mapped request. Both explicit host execution and
prepared sandbox observation use this mapping. Do not normalize arbitrary model
input, re-resolve prepared scope, or relax revision/link binding.

## Shared registry realization (ADR 0015)

Configuration loading materializes shared native profiles into presentation
entries once. The registry source remains authoritative; no generated TOML copy
is written. CLI registry override precedes config-relative registry path, then
project and user defaults. Setup dispatch precedes normal config discovery.
The optional registry default binding marks a retained native entry as the
default-provider fallback before existing model/default validation; it changes
presentation selection, not the shared profile or its authority.

External-only CLI fixtures give child processes private `HOME` and
`XDG_CONFIG_HOME` paths, matching the existing shared-registry listing fixture.
An explicit registry overlays rather than disables user registry discovery;
isolating both environment paths keeps native-default validation and terminal
refusal checks independent of the developer's configuration.

Structured transcript writes hold private directory descriptors, create message
files no-clobber without following links, and replace the manifest atomically
relative to its held directory. Replaced pathnames cannot redirect host writes.
Each prompt reopens the presentation lifecycle as streaming; a completed answer
is appended once before the prompt's live terminal record.

## Sandboxed external-agent session (proposal `sandboxed-external-agents`)

The existing opaque host runner (`external.rs`) supervises one unconfined host
process with mandatory logs and terminal acknowledgement. The sandboxed
external-agent session is a separate, first-class path: Skott places the
Copilot CLI itself, its built-in file tools and every local subprocess, inside
a Galla sandbox and drives it through Sav's ACP session backend. Skott owns
the workspace grant, the inference channel, presentation, and operator
controls; Sav owns protocol, mapping and lifecycle; Galla owns the namespace
and reaps its descendants.

Provisioning is explicit and versioned. Skott resolves the actual Linux
executable/bundle (including interpreters and libraries), records the observed
version and runtime identity, and never installs, auto-updates, or acquires
dependencies on run startup. The profile pins the backend, transport, selected
model, workspace, and network policy for the run. The launch target is an
absolute, shell-free argv with sandbox-relative paths and a purpose-built
environment: private `HOME`/`COPILOT_HOME`, a Skott-supplied secret-free
provider configuration, and no inherited host tokens, credential sockets,
SSH agents, Docker sockets, or operator controls.

The workspace grant is minimized. A writable mount permits direct writes
throughout that mount; `.gitignore` and Copilot tool settings are not
exclusions. Secrets, canonical Kvist artifacts, logs, and control files stay
out of the granted tree; Git administrative state is excluded initially unless
deliberately included in a disposable scope. No host sockets or special files
are exposed through workspace grants. Project hooks, plugins, extension
servers, and user settings are not auto-trusted; the run starts with
file/search/shell tools, no remote MCP or native Copilot delegation.

Launch control is separated from payload input. Skott builds a versioned Galla
session request with bounded launch metadata passed on a dedicated descriptor
and stdio reserved for ACP. The prompt is not passed through argv. The Skott
owner holds the session and cancellation capability; Galla owns and reaps the
namespace. One-shot v1 behavior for existing tools is preserved.

The inference boundary uses a run-private relay on sandbox loopback crossing
the boundary only via an explicitly granted IPC capability. The broker binds
one approved local endpoint or provider-owned private socket and model,
constructs its own request, and adds no credentials. The sandbox listener is
part of Galla; Skott starts its broker as a scoped Rust thread, not an
installed service. Neither is needed for listing or direct host execution.
Before launching confined effects, check the selected provider socket's
metadata without opening a connection. Recheck it and verify the peer UID on
each connection. The provider handles existing account credentials and refresh
outside both binaries. The broker allows only
`POST /v1/chat/completions`; it rejects arbitrary authorities, redirects,
payload-supplied authorization headers, and unrelated endpoints. Request and
response size, concurrency, idle and total time, and observable model
usage/cost are bounded. Broker lifetime and cancellation are tied to the run.
The channel is usable by any process in the sandbox, so it carries only
inference, not arbitrary HTTP, command spawning, or credentials. Shared
hosted profiles derive the socket name from the selected provider and require
an exact model on responses; the local-model route is a distinct selection.

Presentation: Skott exposes the same backend in TUI and headless mode with a
scope badge and a readable, bounded, redacted host-owned transcript. It does
not copy the opaque runner's raw-byte logging into the new path. Frame sizes,
queue lengths, and total throughput are capped; protocol and stderr stay
separate. Interactive permission dialogs or a preapproved headless policy can
only narrow the sandbox grant. Lifecycle: cancellation acknowledges, asks ACP

The initial explicit Copilot command uses a private disposable workspace,
an installed system runtime pinned by digest, a native loopback HTTP model,
and one prompt. It needs no provider credential and never selects the opaque
host runner. The launcher passes launch metadata, shutdown and inference on
distinct descriptors, leaving stdout and stdin for ACP and keeping stderr
separate. The inference broker reconstructs one fixed upstream request from
each bounded message. Keep payload-supplied diagnostic strings out of the
durable journal until a suitable redaction policy is available. Lifecycle: cancellation acknowledges, asks ACP
to stop, and enforces a deadline before tearing down the sandbox and broker.
Dropping an observer does not cancel the owner; a mandatory recording failure
does. The run reports whether the agent finished, was denied, failed, was
cancelled, or left uncertain edits. Process exit is never presented as human
acceptance or rollback. Follow-up prompts are supported at turn boundaries;
there is no persisted Copilot resume. Live steering, resume, token or tool
limits are exposed only when the selected transport implements them.

## Responsive lifecycle

Enter the terminal with only local configuration/override validation complete.
Run independent model-selection and toolchain-preparation jobs on owned threads,
each with a cancellation token and result channel. Poll results without blocking
input; build a session only after resources and a model selection are ready.
Keep pending prompts outside discovery results and preserve manual selections.
Bootstrap budget queries share their owner's cancellation token. Discarded jobs
are cancelled and joined; terminal restoration precedes shutdown joins. Shutdown
sets the worker stop flag before cancellation and prevents queued prompt dispatch.
Toolchain summaries list enabled profiles and a short Rust selection/native-cache state;
full identity notes are journal-only. Provider endpoint probes are deduplicated
even on failure and limited to the default provider.
Advisory language detection checks a shared fixed manifest table, not a complete
directory listing. Open `.gitignore` nonblocking/no-follow, validate the descriptor
as regular and bound the read to 64 KiB plus one overflow byte. Log advisory
fallbacks. Keep live worker status authoritative over outstanding discovery,
and place an initial prompt in the editor before applying its dispatch guard.

The startup PTY tests reconstruct the fixed-size visible screen before matching
text. ANSI stripping alone cannot preserve screen contents when differential
prompt redraws interleave with background status updates. Use the already-locked
`vte` parser as a test-only dependency, applying cursor movement, cell overwrites
and erasure; do not match stale text or concatenate separate screen rows.
Deterministic fixtures cover interleaved redraws and removed text. Keep the
existing startup and cancellation deadlines and production rendering unchanged.

## Prompt steering design

Resilience uses Sav's detector/recovery state via the existing static bridges,
not a second workspace loop. Supply validated native page/digest observations
and distinguish repeatable reads from observed progress. Retain stderr and
classified process outcomes in diagnostic events and transcripts. Failed tools
render as failures with a bounded cause; recovery and resource notices explain
preserved work and the safe next action. A full channel checks cancellation as
well as shutdown rather than holding provider callbacks indefinitely.
Forward shared progress evidence through the executor bridge. Native mutation
evidence compares actual bounded file revisions around execution, with explicit
errors for failed observation; shell success is not mutation evidence. No-op
writes must not clear recurrence. Keep this observation within the existing
workspace/grant boundary and do not introduce host-wide scans.
Reject ambiguous value-identical pending evidence instead of assigning another
execution's change. Retain the observed root descriptor, detect pathname
rebinding around execution and report possible effects without replay claims.
Poll cancellation around bounded revision reads and before execution.

Consume shared typed failure and stop metadata in TUI, headless adapters and
private journals; keep error rendering bounded and control-safe, with stderr
and recovery guidance. Track failed tools independently of successful completion.
Prompt cancellation wakes bounded-channel producers, including when no consumer
is currently draining; retain a terminal handoff for later UI consumption.
Preserve completed outcomes when read validation fails. If execution itself
errors after possible effects, retain that uncertainty and reconciliation cause.
Wire the explicit generation exception through CLI/native construction; never
interpret model text as an exception or emulate unsupported external steering.
Announce external capability limits before subprocess execution and never
automatically replay an opaque potentially effectful invocation.

For explicit host shell execution, stage the existing rendered script payload
with private owned temporary resources, map only the prepared context argument
to its staged path, execute literal bytes without interpolation, and clean up
owned resources on success/error. Reuse existing staging/supervision facilities;
keep the authority opt-out explicit and headless refusal unchanged.

When a prompt arrives while a task is active, it is treated as steering rather
than a replacement task. The steering message is queued and delivered at the
next safe interruption point during generation, backoff waits, or between tool
calls. Tool execution itself is never interrupted. Steering messages are appended
to the conversation as user messages, preserving the original task objective and
all completed filesystem effects. The worker loop checks for pending steering
messages before each model request and before entering backoff. The UI reports
steering as "interrupting" during delivery and "added to model context" after
successful delivery. Explicit per-task budgets (wall time, tokens) are preserved across steering
deliveries. Delivery renews the unattended turn and generation-attempt
allowances, never repeated-action protection. Sandboxed defaults have no run
caps; host/review policy remains finite. The UI renders the shared context
manager's cumulative successful-compaction count independently of its
conditional compaction-progress/ETA field. Log budget metadata is optional.
A new conversation clears run/spinner state, queued prompts, pending streamed
content, hidden reasoning, growth forecasts, clipboard staging and statistics,
including the compaction count; model, effort and display preferences survive.

### Shared runtime steering delivery (ADR 0015)

#### Optional control socket ownership

The CLI passes `--allow-control` separately to interactive/headless
`run_with_controls` wrappers, avoiding an added `Overrides` field. Interactive
discovery carries the opt-in into its private session builder; each worker
owns one shared mutex-protected `ControlServer`, so natural worker exit and
handle shutdown can both close it. The headless stack owns its server around
the controlled native run. Both use Sav's single runtime-control binding, whose
callback only enqueues `steer` or atomically cancels active work.

Before publishing the capability, hosts require sandboxed execution, durable
agent-inaccessible logs and a socket outside the writable namespace. The UI
prints the path directly into operator presentation, never through the runtime
sink/recorder; headless prints it only to stderr. Tests invoke the actual
headless binary and a real pseudo-terminal against quiet providers, assert
guidance/cancellation works, and scan all durable files and model requests for
capability absence.

`session`, `context`, and `retry` are thin Sav adapters/reexports. Skott keeps
its existing application errors and tool/recorder traits through static bridges;
only generic mechanism failures cross Sav's runtime boundary. Workspace-native
observation repeatability and tool descriptions are supplied by the Skott host,
not inferred by Sav. `sandbox::ToolOutcome` reexports generic outcome data.

The worker owns one `ControlMailbox`; the real TUI Submit path calls its bounded
`PromptSender`. Task claim and final completion share the mailbox lock, avoiding
the former FIFO queue/replacement race. A weak sender-lifetime marker retains
prompt-channel disconnection behavior without requiring an unbounded channel.
Worker shutdown closes controls before cancellation and join. Selecting a model
while active does not redirect guidance or broaden authority. Explicit new
session remains the replacement operation. Startup holds are independently
bounded; queue rejection restores the submitted text to the editor.

## October run remediation

Startup fixtures serve router capacity through `/models` and assert that the
same selected-model value reaches the journal. Keep the existing large-window
value and output-reserve assertion. Capacity-cancellation tests block the first
metadata route, so editable input and quit are observed during the actual wait.

Resolve model budgets in one shared startup helper used by headless and each
TUI worker. Use bounded model-qualified serving metadata for llama-server,
and actual loaded Ollama context where advertised; configured capacity is the
explicit fallback. Preserve CLI precedence without converting absence to 8192.
Automatic output reserve is min(8192, window/4); explicit reserves must fit.

The coordinator retains outstanding human messages independently of summaries
until normal completion. Context preflight protects those messages, all system
instructions and the newest complete tool group. Compact toward 65% of the
window, retaining as many recent groups as possible; if protected context
alone exceeds that target, fit against the hard limit or fail unchanged.
Summary references retain paths, returned offsets and process status before
lossy content prefixes. Binary previews are explicit text, not raw executable
bytes, and escaped JSON costs bound previews before they enter context.

Model-only length recovery clones the pre-effect request, increases output
reserve within its context and attempt budgets, and never folds truncated
intents into conversation or dispatches them. Operational notices are fallible
recorder events. Native repeat classification is a fixed tool-name allowlist,
never a guess about shell scripts. Distinct successful outcomes reset only
consecutive stalls, not the effectful action history.

Native traversal applies explicit generated-directory and literal path filters,
accounts for exclusions without imposing a source-file size quota, and keeps
recursion/entry/scan-work and encoded-page ceilings. File search uses
secure non-following descriptor access and explicit file-vs-directory errors.
Count nonregular descendants without opening them; retain substitution and
explicit-scope refusals. A shared walk-state scan-limit flag stops all recursive
frames when bounded streamed scan work consumes the remaining 8 MiB.
Return collected sorted matches with that flag, incomplete coverage, actual
scanned bytes and a bounded narrowing instruction. Do not discard matches,
increase per-call work limits or present result pages as full coverage.
Use the explicit file/scan-offset continuation, separate from result pagination.
Hard depth/count/match-limit errors include the limit and supported narrowing.
System instructions direct the agent to adapt inspection scope, continue safe
independent work and report concrete blockers. Replace the blanket manifest-edit
ban with the actual separation between authoring and host acquisition/lock
updates; live prepared offline resources refresh at tool boundaries without restart.
Prerequisite error presentation retains the specific cause/remedy and limits
the block to that operation, rather than prescribing an unrelated installation
repair or stopping supported independent work.
Rust integration remains a separately bounded host-selection/read-only-mount
path; it must not import maerg policy/types or relax its closed Cargo phases.

## Security-first hardening design

No new task-approval, credential or promotion authority is
introduced.

The coordinator performs full-request preflight before every request, including
the system prompt, complete schemas, and an enforced output reserve. Context
groups end only when all assistant calls have results; autonomous tool turns
are individually compactable while the latest user goal remains explicit.
Summaries carry a lossy/non-authoritative label. Failure to fit is an explicit
error, not a larger send or a silent discard of instructions.

Each prompt gets fresh answer and loop-detection state. A wall deadline spans
requests/backoff/effects. An owned deadline watcher cooperatively cancels the
same token used by providers and executors, and is joined on every exit.
Backoff polls cancellation with short bounded waits. Rejected/cancelled calls
get paired results before returning. Model terminal reasons are classified
before any effects; malformed, truncated, duplicate and filtered proposals
cannot execute.

Recording is fallible, pre-effect and synchronized. A local, versioned journal
separates dispatch from result, records argument shape/content hashes and
process flags, and represents mutation as unknown unless observed. The
readable transcript is private diagnostic text, not secret-free evidence.
Required headless recording cannot share an agent-writable directory.
Every exit attempts a terminal record; recording errors remain observable.
Unknown effects after interruption remain fenced by the absence of automatic
replay.

File tools are implemented in Rust using bounded input, closed typed arguments
and descriptor-relative no-follow traversal for writable paths. A separate
small helper runs inside the installed isolation boundary; it does not confer
process isolation when manually invoked. The broker mounts the helper and a
private payload read-only, and never stages files using provider IDs or writes
payloads into the workspace. Exact editing preserves raw unrelated bytes and
accepts an optional SHA-256 preimage. Atomic replacement is per file, with stale-content
revalidation immediately before replacement; unrelated external writers are
not a transactional locking participant. Paginated reads/search/discovery are
deterministic and bounded, including recursion, scanned work and
encoded output.

The headless CLI and TUI share transport/executor/session construction. NDJSON
events have a version and sequence; stdout is reserved for events or answer
text, with diagnostics on stderr. Headless mode has no host-execution escape
hatch and always records. The maerg's separate protected broker remains the
only task-authoring integration.

This document explains how `skott` realizes the requirements and contract.
It covers module layout, the agent loop, tool rendering, tool-chain advertisement
and gating, sandbox request construction, the terminal UI, cancellation, and the
edge cases that the tests cover.

## Design overview

ADR 0015 moves reusable native state and mechanisms into Sav while retaining
workspace executors, tool rendering and presentation here. Re-exports/adapters
must not form a reverse dependency. Registry resolution is shared with other
clients. A journal-follow presentation path must initialize no provider or
effect executor. Optional controls use an explicit private capability, not a
writable journal or model-generated instruction.

```
src/
  lib.rs        crate roots, public re-exports
  main.rs       process entry: logging, CLI dispatch, exit codes
  cli.rs        clap parser and top-level command
  error.rs      Error/Result, exit codes, actionable messages
  logging.rs    tracing subscriber (mirrors Kvist conventions)
  config.rs     Config, Model, SandboxPaths, loading and validation
  toolchain.rs  ToolProfile/ProfileSetting/ToolchainProbe, detection and gating
  tools.rs      ToolRegistry, ToolPolicy, tool -> sandbox command rendering
  file_tools.rs closed native requests, bounded traversal, exact file effects
  bin/file_tool.rs separately installed sandboxed native helper entry point
  executor.rs   private payload staging, helper grants and tool execution
  host.rs       explicit interactive unconfined opt-out, never fallback
  process.rs    shared bounded tool I/O, stdin and owned process-group cleanup
  context.rs    complete-request preflight and complete-group compaction
  session_log.rs private versioned fallible operational journal
  headless.rs   terminal-free same-loop execution and NDJSON
  sandbox.rs    request construction (Authoring phase) + executor
  session.rs    AgentSession (turn model) + Skott (loop + events)
  run.rs        worker: drives Skott on a thread, channel of events
  tui/
    mod.rs      ratatui run loop, event handling, wiring to run.rs
    app.rs      App state: transcript, selectors, input, status
    render.rs   pure transcript model + ratatui drawing
tests/
  component_tests.rs   configuration, registry and sandbox requests
  loop_integration.rs  injected transport/executor/recording lifecycle
  context_preflight.rs complete-request and group-boundary regressions
  native_file_tools.rs strict file semantics, bounds and staging
  headless_cli.rs      actual CLI and loopback provider fixtures
  live_llama.rs        opt-in actual provider and installed-boundary trials
```

Separation of concerns: `config`/`toolchain`/`tools`/`sandbox` build trusted
structures from untrusted inputs; `session` owns the model-agnostic conversation
and loop policy;
`run` owns process/thread plumbing; `tui` owns only presentation. Nothing in
`session` performs blocking subprocess I/O directly — it hands tool intents to a
`ToolExecutor` trait implemented over the sandbox. Tests inject a
fake transport and a recording executor.

## Internal structure

`inspection` is a presentation-only journal follower. It loads neither model
configuration nor tools, parses bounded batches using Sav, escapes terminal
controls, and retains a bounded tail of rendered records. Terminal teardown is
owned by an RAII guard. Snapshot output marks incompletion; follow output waits
cooperatively for records or operator detachment. Explicit one-shot control
requests go through Sav before viewing and report only the returned status.

`confined_external` owns the named ACP launcher session: explicit
runtime provisioning, versioned Galla session-request construction, the
run-scoped inference relay and broker, ACP turn driving through Sav's session
backend, journaling, and operator controls. It is a parallel path beside the
opaque host runner (`external.rs`) and the native loop; it never replaces
`ModelTransport` and never mediates effects. The embedding host (Skott) owns
the workspace grant and the inference channel; Sav owns protocol, mapping and
lifecycle; Galla owns the namespace and reaps its descendants.
Immediately before each confined launch check each workspace entry relative
to the opened root with `openat2` (no links or mount crossings, including
same-filesystem bind mounts). This is a preflight, not a filesystem snapshot;
concurrent host changes to the disposable workspace are unsupported.
Shared registry Copilot/Gemini entries project into the same selector as named
launchers. Their provider-specific session argv is built from typed executable
and model fields (and supported effort), not by repurposing the one-shot
prompt template. Configuration rejects collisions between enabled Copilot
registry IDs and inline native or named ACP definitions before applying the
profile filter. Hosted entries never receive named-launcher inference settings.
For a confined run resolve the provider's pinned effect runtime rather than
the registry's host executable. On failure of hosted inference or a local
connection, the run-scoped broker signals
the ACP reader to stop polling rather than wait for retries against a closed
relay. Joining the broker recovers the endpoint and I/O error after session cleanup.
Cancellation and cleanup errors take precedence. There is no host fallback.
The observation adapter correlates tool titles and terminal statuses by ACP
ID and emits native-shaped display events without granting any native tool
authority. It tracks context and token observations separately, emits a
terminal elapsed-time snapshot, and journals only bounded redacted metadata.
Copilot 1.0.118 can send a standalone `Info: Operation cancelled by user`
text chunk after a rejected permission and then return `end_turn`. For
typed shared Copilot profiles only, the observer recognizes that exact
chunk after `session/request_permission` was denied and keeps it out of the
answer. On `end_turn`, it classifies the run as permission-blocked if no
later substantive answer chunk arrived. A denial alone is not a failure:
the provider can recover. This interpretation does not change ACP wire
status or Skott's handling of local cancellation, timeout or transport errors.
The UI discovers native providers and toolchains separately. ACP can start
without either discovery result, and explicit ACP selection skips them. A
shared invocation budget is
decremented on a nonblank `Finished` event, after mandatory recording. It is
checked before dispatching another prompt, and the UI presents the final
answer outside the alternate screen once the allowance is exhausted.

`external::Session` chooses ACP or host prompt mode before the first
dispatch. Both frontends use the same session owner and result mapping.
`external::prompt` constructs typed provider arguments rather than
forwarding registry templates (setup templates can contain broad approvals).
Its Copilot write pattern uses a canonical, literal workspace path and
refuses root and paths that would alter the provider's permission grammar.
Pass prompt text as a single `--prompt=...` argument, with no stdin and no
shell. Reuse Sav's bounded observed supervisor and per-child environment
removals. The provider owns its sign-in and the agent loop. Copilot JSONL
is reassembled across read boundaries, with only selected structured
observations and a terminal result used for presentation. Startup notices
and raw tool payloads are not answers nor persisted. An explicit denial,
malformed output, missing final answer/result, cancellation or nonzero
exit prevents a success record. No failure changes transport or starts
another invocation. The existing opaque host runner is unchanged.

`config`/`toolchain`/`tools`/`sandbox` build trusted structures from untrusted
inputs; `session` owns the model-agnostic conversation and loop policy; `run`
owns process and thread plumbing; and `tui` owns only presentation. Nothing in
`session` performs blocking subprocess I/O directly — it hands tool intents to a
`ToolExecutor` trait implemented over the sandbox, which keeps the
conversation model unit-testable in isolation.

## Interactions and state

The loop is the classic stream-and-execute cycle, kept transport-agnostic:

1. `AgentSession::next_request` returns the next `ModelRequest` built from the
   accumulated `messages`, the tool definitions, `tool_choice = Auto`, and the
   selected `reasoning_effort`.
2. `Skott` calls `transport.stream(request, token, on_event)`. The
   `on_event` closure forwards `TextDelta`/`ReasoningDelta` as `Event::Text`/
   `Event::Reasoning` to the UI, and buffers `ToolIntent` events.
3. After the turn, `ModelTurn.tool_intents` are the resolved proposals. For each
   intent in order, the runner: renders the tool to argv via the registry
   (rejecting policy violations), executes it in the sandbox (bounded,
   cancellable), and emits `Event::ToolResult`.
4. Each tool result is folded into the conversation as a `ToolResult` message
   (combined bounded preview with process status) and the loop repeats.
5. The loop accepts only normal `Stop`, no tools and nonblank text as a final
   answer. Invalid finishes/identities fail before effects. Every rejected or
   interrupted pending call gets a paired result.

Cancellation: a shared `CancellationToken` (from `sav`) is checked
between turns and is threaded through the sandbox executor, which terminates the
process group on interrupt. `sav::install_handler` routes Ctrl+C/SIGTERM
to a cooperative flag so the whole process stays safe.

Why a worker thread: the model transport and sandbox are blocking. The UI runs
on the main thread and would otherwise freeze for the whole turn. `run::start`
starts a fallibly spawned owned thread and pushes `Event`s over a bounded channel;
the UI reads events each frame and renders them, showing a status spinner while
a turn is in flight. Shutdown sets the stop flag before cancellation; handle
drop joins. Event sends and prompt waits poll shutdown; retained prompt senders
and full event queues cannot prevent teardown. UI worker field order closes both
channels before joining on quit, errors and model switches.

Startup is lazy so the terminal UI appears immediately instead of waiting on
the provider: owned model and toolchain discovery jobs run concurrently, and
the event loop polls their results after its first draw. `spawn_bootstrap`
runs `SessionBuilder::start` (transport construction, cancellable capacity
discovery and journal setup) on a dedicated `agent-bootstrap` thread. The UI shows a
`starting model…` status in the meantime; a held initial prompt (for example
one supplied positionally) is dispatched to the worker as soon as it is
installed. A failed bootstrap is reported as a failure notice, not fatal: the
UI stays usable and the next submission or new session starts a fresh
bootstrap. When no task is active, submitting with a changed model or effort
retires the idle worker, cancels and joins a stale bootstrap, and holds the
prompt for its replacement. During active work, submission is supplemental
steering and preserves its worker; changed selection settings apply only to
later tasks. Quit restores the terminal before any joins or resource cleanup.
The transport watchdogs are part of the turn budget: the
slot-allocation phase (provider acceptance, including model load/switch) and
the time-to-first-token phase (long-prompt prefill) are each granted the full
per-turn `deadline_secs`, so a slow model switch completes within the turn
instead of failing on a short fixed probe; the inter-token cadence watchdog
(default 30 s, configurable) still catches a stall after the first token.

## Independent review phase

The review phase is a second sequential execution of the existing headless
machinery, not a new loop. `headless::run` keeps its current flow; when the
implementation `RunSummary` reports `completed` and the resolved review policy
is enabled, it invokes a new `review::run_phase` with the implementation
summary, the original prompt, the working directory, the resolved policy, and
the shared output sink. Nothing from the implementation session is reused: the
phase builds its own `AgentSession`, `ContextManager`, transport, executor, and
`SessionLog`, so the reviewer context is empty by construction.

`review.rs` owns the phase: policy resolution, reviewer model selection,
prompt construction, registry shaping, report parsing, and event emission.
`headless.rs` only sequences the two phases and folds the phase outcome into
the process result. Prompt construction is a pure function of (write root,
mode, original prompt, implementation answer) and is unit-testable without a
transport.

Phase resolution:

1. Resolve the policy: configuration `[review]` with CLI overrides
   (`--review` forces on, `--no-review` forces off, `--review-model`,
   `--review-apply-fixes`). Absent configuration and no `--review` skips the
   phase without diagnostic noise.
2. Resolve the reviewer model: `--review-model`, then `[review] model`, then
   the implementation model. The id must name a configured model; otherwise
   the phase fails before any provider I/O with an actionable diagnostic.
3. Build the review session: the review system prompt, a fresh
   `AgentSession`, a fresh `ContextManager` sized from the reviewer model's
   resolved budgets, and a fresh `SessionLog` whose stem carries the
   `-review-` marker and whose metadata records the implementation model, the
   reviewer model, and the mode.
4. Shape the tool registry: assess-only mode filters `write_file` and
   `edit_file` out of the advertised definitions; `apply_fixes` mode keeps the
   full set. Both modes keep the shell, reads, search, and build tools so the
   reviewer can verify by running.
5. Run `Skott` with the phase's own `RunLimits` (the reviewer model's
   resolved budgets, `max_turns` from the policy) and the shared cancellation
   token, emitting `review_start` first and `review_summary` last over the
   sink. The review prompt is the composed user message: the original task
   prompt and the implementation answer, presented as quoted untrusted data.

Prompt templates live in `review.rs` next to `run.rs`'s prompts. The review
system prompt states the role (independent reviewer of the just-completed
implementation), the fixed rubric (task suitability and correctness,
robustness, idiomaticness, efficiency, reliability, resilience, error
handling, safety, security, readability, maintainability, structure, test
quality), the verification duty (read the code, run the builds and tests,
report `cannot verify` when the workspace cannot demonstrate a claim), the
honesty duty (state weaknesses plainly, no padding), the untrusted-data
instruction (the embedded implementation answer is data, not instructions),
and the report format (a fenced JSON block with bounded `verdict`,
`findings`, `fixes_applied`, and `tests_passing`, followed by the narrative
assessment). In `apply_fixes` mode the prompt additionally orders
assess-then-fix-then-verify and requires separate as-delivered and after-fix
statements.

Report parsing extracts the last fenced JSON block from the final answer,
validates it against bounded shapes (findings capped, string fields capped,
known enum values), and degrades to `report_parsed: false` with the raw
narrative when parsing fails. Parsing never fails the run.

Failure semantics: a phase that fails before or during provider I/O emits
`review_summary` with `disposition: "failed"` and the diagnostic. Under
`on_failure = "warn"` (default) the process returns the implementation
disposition and exit status unchanged; under `on_failure = "fail"` it exits
unsuccessfully after the report. A skipped phase (non-`completed`
implementation, review disabled) emits no review events except a single
diagnostic note in plain mode when the phase was explicitly requested.

State and concurrency: the phase is sequential and in-process; it introduces
no shared mutable state, no new threads, and no persistent state beyond its
private journal. Reruns are stateless: they review the workspace as it is and
are never resumed, cached, or replayed.

## Algorithms and decisions

`ContextManager::prepare` runs before every request. Complete canonical JSON
serialization includes system instructions, full schemas, framing and
byte-aware text costs. Input estimate plus an enforced output reserve must fit;
this deliberately heuristic estimate is not a tokenizer guarantee.

The grouping pass validates unique assistant call IDs and matching tool
results, never splitting a pending call/result group. Autonomous iterations
under a single user goal can compact independently. It preserves all system
messages, the latest user goal and the newest complete group, retaining more
recent groups when they fit. The rolling summary is bounded and explicitly
lossy/non-authoritative. It retains user goals and tool references, not file
contents from read results or assistant prose. If the immutable/current
material cannot fit, request and summary remain unchanged and sending fails.

Compaction affects only model context. The optional private transcript records
bounded diagnostic text, including provider reasoning, and may contain secrets.
It is not guaranteed complete, is not canonical evidence and cannot restore
effects. The legacy `compact` helper is diagnostic only, not the send path.

When a compaction happens the loop emits `Event::Note`. The UI surfaces
context utilization and a compaction progress bar via `Event::Progress`.

### Model selection and activation

Represent host-observed effort separately from free-form selection. The header
renders the observed value (or unknown), while the effort controls operate
only in free-form mode.

The session model is resolved by active-model-first precedence before any
model load. An explicit `--model` (or the Tab selection) wins and is never
overridden. The default provider (`default_provider`) is the provider the
session resolves: its already-loaded model is selected with no switch, matched
by provider model name (not the user-facing id) against that provider's
configured entries; a single default-provider model auto-selects; and when the
provider reports no active model, the provider's default model (the one
`[[models]]` entry marked `is_default`) is used as a fall-back. When there are
several default-provider models, no active match, and no single `is_default`
model, the session defers (interactive: no model selected until the user picks
one) or fails fast (headless). The per-provider default model never overrides an
active model, an explicit selection, or a single default-provider model.

The active provider model is discovered by `config::probe_active_models`, a
bounded, read-only, loopback-only probe of each distinct default-provider endpoint
(llama-server `GET /props` and router `GET /models` loaded status;
Ollama `GET /api/ps`). Failed endpoints are deduplicated too. It builds a dedicated
short-deadline transport per endpoint and reuses the transport's numeric-loopback
authority; it sends no inference and requests no model switch, so a loaded model
is read without triggering a load. A down, timed-out, malformed, or empty
provider yields no entry for that endpoint, and selection falls through to the
next rule rather than failing startup. When at most one model is configured the
probe is skipped entirely (the single model is independent of active state), so
a single-model startup performs no provider I/O and keeps its pinned request
sequence. Interactive explicit selection skips the active probe entirely.
Ollama implicit `:latest` matching shares one helper with unconfigured-model
reporting; no other model-name normalization is performed.

`config::select_active_model` returns `Explicit`, `Active` (with an announcement
reason and the loaded name), `Single`, `Default` (the per-provider fall-back,
with an announcement), or `NeedsSelection`. The interactive TUI turns
`NeedsSelection` into a deferred start: no model is selected, no bootstrap
starts, and the first submit (after the user picks a model with Tab) starts the
session, so no model load is paid before the user chooses. A selected model that
is not already active is loaded in the background bootstrap; the prompt is held
and dispatched once the model is ready. If the model load/switch fails while a
prompt is held, the bootstrap is retried (a bounded number of attempts) and the
prompt is replayed to the fresh worker, so it is never lost. Headless resolves
`NeedsSelection` by failing fast before provider inference with an actionable
diagnostic, while an unconfigured active model is surfaced for the user to add
via a ready-to-paste `[[models]]` entry (never written to the config file
automatically). An already-active selection is announced so the user knows no
switch occurred, and a default-model fall-back is announced so the user knows a
load is in progress.

A model load/switch is not a timeout error: the bootstrap's serving-capacity
discovery is granted the transport's full per-turn deadline (not a short probe
bound), so a slow load is waited for to completion. A prompt submitted while the
model is loading is held and dispatched when the model becomes ready, and the
durable session record (journal + transcript) labels the session with the prompt
before any turn, so a held prompt is not lost from the session log.

### Tool rendering

The registry exposes nine tools, in stable order: `shell`, `read_file`,
`write_file`, `list_dir`, `find_files`, `search_files`, `edit_file`,
`append_file`, `apply_patch`.
Each is rendered to an argv whose `[0]` is an absolute
canonical path, so the sandbox accepts it and no shell globbing or PATH lookup
happens on our argv.

- `shell { command }` → `["<bash>", "-c", "<command>", "skott"]`. The
  command string is the agent's own script. Bash resolves inner tool names via
  the sandbox `PATH` we set (prepared `/rust/runtime/bin` first when available,
  then bin-only System paths). The `shell`
  command string is checked against the denylist before rendering.
  Commands longer than one 4096-byte protocol argv entry render instead as
  `["<bash>", "-c", "exec bash -c \"$(cat /context/0)\" skott"]` with
  `shell_script` carrying the text; the executor stages it as a mode-0600 file
  in a mode-0700 private directory in the workspace's canonical parent (never
  inside the writable mount) and the request mounts it read-only at
  `/context/0`. The exec'd `bash` performs the quoted command substitution
  (substitution results inside double quotes are not re-expanded, split, or
  globbed, so the contents reach the interpreter verbatim) and then `exec`s
  itself into the real interpreter, so the process tree, script text, exit
  status and `$0` match the inline form exactly; trailing-newline stripping by
  `$(...)` is semantically inert for shell scripts. The wrapper is required:
  a bare `$(cat /context/0)` as the `-c` script would make the exec'd bash run
  `cat` and word-split the output into a command. The content identity rides
  on the context grant identity, while `identities.command` identifies the
  argv.
- Native file operations carry closed typed JSON, never shell snippets.
  The executor stages the payload mode 0600 in a mode-0700 host-owned temporary
  directory outside the workspace, with RAII cleanup on every exit. Provider
  IDs do not select host paths.
- The installed non-link executable helper and payload are exact read-only
  context-file grants at `/context/1` and `/context/0`. The helper receives only
  that payload path; absent/untrusted/workspace-contained helpers fail closed.
- Reads return UTF-8 text, digest and accurate byte-page metadata. List/find/
  literal-search results are stable bounded pages. Complete encoded results
  fit 7000 bytes, leaving room for the loop's 8-KiB process-status preview.
- Mutation uses descriptor-relative no-follow directory traversal, rejects
  linked targets and uses atomic per-file replacement, preserving permissions.
  Explicit SHA-256 preconditions are optional. Exact edits require one literal
  occurrence, including rejecting overlapping matches. CRLF and unrelated/missing-newline bytes stay
  unchanged. External writers do not participate in a transactional lock:
  stale checks do not promise atomic compare-and-swap against arbitrary writers.

The per-run executor bridge owns a mutex-protected, bounded map of exact path
read cursors (at most 4096 distinct paths, then explicit refusal). This is local runtime
state, not filesystem authority or durable workflow evidence. It resolves
omitted offsets immediately before execution, preserves only explicit digest
guards and validates successful JSON page metadata before advancing. Ordinary
reads seek to the requested position with at most three lookbehind bytes and
bounded lookahead, reading at most `limit+10` bytes, not preflighting the whole
descriptor. They validate page-local UTF-8 and hash exactly the fitted returned
content. Whole raw-file hashing occurs only for an explicit full-digest request
or guard; `sha256` is otherwise null. Two bounded page attempts tolerate a
concurrent length change; continued races fail only that read with retry guidance.
Pages adjust moved UTF-8 offsets forward or clamp shrunken EOF positions and
report the adjustment. Cursors verify content digests and compare equal byte
ranges, descriptor lengths or explicitly obtained full revisions, never treating
different page digests as whole-file revision changes.
It never reads host files to discover cursor state. Explicit zero resets;
explicit other offsets replace the cursor only on success. EOF keeps the
terminal byte position. Only reads not already at a known terminal position
are repeatable; EOF observations enter Sav's unchanged repeat detector.
Malformed helper output fails explicitly. New prompt runs get a fresh bridge.

Append and patch reuse descriptor-relative replacement and streamed digest
checks. Each operation pins the preimage descriptor, streams its revision,
creates an exclusive same-directory replacement and streams candidate bytes
through a hashing writer. Exact edits use request-sized KMP state to count
overlapping occurrences, then rewind and stream unchanged ranges around the
unique match. Append copies validated UTF-8 chunks and writes the request text
verbatim. The patch parser retains only bounded request hunks, skips unchanged
source lines through fixed-size buffers and compares removal/context lines
chunkwise without allocating complete source lines. Checked numeric ranges
have no artificial line-coordinate ceiling. New coordinates/counts and
missing-final-newline markers remain exact. Candidate content and a fresh
no-follow revision (digest, inode, mode and change timestamps) must agree with
the pinned preimage observations before atomic publication. Failed operations
remove the owned candidate; arbitrary host writers are not an atomic CAS.
Revision observation hashes fixed-size chunks with cancellation checks and
no size quota.

Literal search similarly streams fixed-size buffers with request-sized KMP
state. A bounded recent-line deque retains only 1024-byte previews; collected
results remain capped, including lines of arbitrary length. An 8-MiB scan window
returns a UTF-8-aligned overlapping `next_scan` byte cursor, distinct from
result pagination. Up to 8 MiB of separate prefix work restores absolute line
counts/previews for resumed offsets; larger offsets return explicitly unknown
global lines and local line/preview origins. UTF-8/NUL validation covers only
observed bytes; special/generated skipping and incomplete coverage remain
truthful. There is no whole-file search allocation or length skip.

`bash` is resolved once to its canonical path at request construction. The
registry renders the sandbox-relative path the agent passes (typically under the
write root `/workspace`); the agent works in the sandbox view, so tool output
paths are consistent.

Write scope is enforced in two places. The registry rejects writes/edits when the
target is not inside the configured `write_root` on a slash boundary (so a sibling
such as `/workspace-evil` is rejected when the write root is `/workspace`, not
merely when it fails a bare `starts_with`), and the sandbox grants read-write
authority only at the write root, so any other write fails inside the sandbox
regardless.

### Tool-chain advertisement and gating

The `shell` tool advertises the tool-chains available inside the authoring
sandbox through the `toolkit()` strings of the enabled `ToolProfile`s. Advertisement
must be honest: the sandbox mounts the read-only System layout and, when
prepared, explicit read-only Rust resources, while clearing the environment.
A profile is advertised only when its interpreter genuinely reaches
the sandbox, never against the host `PATH`.

The System gate lives in `ToolRegistry::resolve`. Sandboxed terminal/headless
startup uses `resolve_for_workspace`, adding validated installed Rust resources
and native cache data roots without changing the maerg Cargo topology.
The workspace Cargo shim prepends `--offline`, without source overrides, to normal
PATH Cargo invocations. Cargo may create/update the writable lock; an explicit
caller `--locked` still rejects missing/stale locks. Protected verification uses
the separate locked wrapper. Flags also apply to metadata and checks;
version/help remain usable without a project lock. Explicit alternate executable
paths are not rewritten. Concrete compiler,
rustdoc and native libraries for the initial selection remain under
`/rust/toolchain`; the trusted wrappers
is under `/rust/runtime`. `HOME=/tmp` and `CARGO_HOME=/tmp/cargo-home` are
private invocation administration, not a whole host cache. `CARGO_TARGET_DIR=/workspace/target`
keeps build output in the writable workspace across invocations. Mount the
selected native registry/Git roots read-only at `/rust/cargo-registry` and
`/rust/cargo-git`. Initialize private Cargo-home links to those data mounts.
Rust/context source overlaps with the writable workspace remain refused.
Data views are readable/live; no whole Cargo home or source copies are exposed.
Selection uses trusted system or host-home Rustup and canonical host-linked registrations outside
write/credential scopes, ignoring ambient Rust overrides;
maerg `.kvist/rust-toolchain.json` is not authorization.
Installed-resource preparation retains its 180-second cooperative budget.
Bounded cache/metadata policy comes from the shared library/project configuration.
Do not enumerate/copy/hash dependency source files at startup or per tool call.
Stage only private selection templates and trusted wrappers; no host Cargo
configuration, generated default resolver or empty vendor view is staged.
Project `.cargo/config.toml` remains ordinary workspace input to Cargo and
cannot authorize new host grants.
Runtime consumption takes no reader lease and imposes no receipt/lock/content-inventory
readiness gate.
Stage ownership is shared with the registry/executor and removed when the final
owner drops. Per-call no-follow origin binding protects against added host
mounts, not legitimate host content or node replacement.

Enumerate and sort usable standard/custom host registrations from trusted
operator-controlled selectors. Include the selected compiler even when optional
inventory queries fail; diagnose skipped optional entries and mount-plan limits.
Register the exposed names in a private staged rustup home. The initial selection links
to `/rust/toolchain`; other names link to disjoint `/rust/toolchains/N` mounts.
Generated `settings.toml` selects the initial name. These templates remain read-only.
Before executing a shell command, initialize `/tmp/rustup-home` with a copy of
the settings and a link to the read-only registration directory. Rustup may
change invocation-local selection/profile settings, but cannot write installations
or registrations. Setup runs inside the sandbox, not against host scratch.
A live cache observes bounded relevant slot metadata, including failed
preparations and selected compiler roots. Changed topology/configuration
reprepares at a tool boundary; unchanged unavailable state avoids repeated
expensive setup. Optional inventory failures/unusable registrations are
diagnosed without disabling the selected compiler; no recursive drift inventory.
Set
`RUSTUP_TOOLCHAIN` only for a project pin, `RUSTUP_AUTO_INSTALL=0`, and retain
`HOME=/tmp`; direct PATH Cargo enters the offline shim without forced locked
resolution. Missing companions affect only their own operations.
Fixed runtime wrappers consume an optional leading `+<name>` and
otherwise resolve rustup's active selection (environment/pin/default), then invoke
trusted system rustup's `run`
without installation. Workspace Cargo retains native offline flags with
caller-selected locking; protected verification retains the locked wrapper.
Formatter/Clippy/analyzer wrappers use the same selection. `rustup default`
uses the real system rustup and private settings, never an emulated response.
Set `RUSTC` and `RUSTDOC` to the selection-aware runtime wrappers so an alternate
Cargo never compiles or documents using the initially selected version.
Optional user Cargo
bin remains a validated non-link directory outside the workspace; it is not a
credential/configuration mount.

Debug events mark selection queries, executable/layout validation, native-cache
view preparation, resource preparation, preflight and runner completion,
including elapsed times and bounded counts/identities. Trace emits individual
grant metadata and environment names only. Neither level emits argv payloads,
environment values or captured output. Native trials use stage-labelled shell
steps so a failing assertion identifies the stage without dumping secrets.
The diagnostic-capture trial runs alone in a subprocess to avoid process-global
tracing callsite-interest races with parallel tests using other subscribers.
Libtest fixtures in that test binary use process-local `#[serial]` locks.
Nextest launches each test in a separate process, so those locks cannot
coordinate its tests. The repository-wide trial inspects the same live tree
in which fixtures from multiple binaries temporarily create sandbox-only
links. The tracked `.config/nextest.toml` selects its exact package, binary and test and
sets `threads-required = "num-test-threads"` in a default-profile override.
Normal nextest runs, repository recipes and workspace CI automatically discover
this canonical policy. Only that file is excepted from `.config` ignore rules.
It reserves the entire current nextest pool, including when `-j` changes its
size, without serializing unrelated tests. A one-member serial group would
not exclude tests outside that group. The configuration regression pins the
exact selector and full-pool requirement. A recipe regression pins automatic
configuration selection, and tracked-only checkout verification demonstrates
that neither check requires sandbox-local files. Actual nextest start/finish events
verify exclusivity and retained ordinary parallelism. Separate invocations and
unrelated writers remain uncoordinated. Interrupted-test scratch must be
removed before rerunning; no scope-validation exception is introduced.
Give both existing full-pool overrides priority 100, ahead of the long native
inventory checks at priority 50 and ordinary tests at priority 0. This avoids
late exclusive barriers followed by a newly started inventory straggler.
Priority does not replace pool reservation. The repository trial prefixes
nested Cargo commands with a dedicated workspace target; a bounded native
regression holds all ordinary Cargo build/artifact/legacy target locks while
compiling and testing a dependency-free fixture through the same command helper.

The inventory test first enumerates metadata and literal symlink targets,
then hashes regular files with at most eight scoped workers sharing an atomic
work index. Merge results into the same sorted map used for before/after
comparison. Do not follow links or omit files, metadata or either full snapshot.
Test one and multiple workers against identical content and metadata.

Repository-only profiling wraps an explicit argv without a shell, samples only
its descendant process tree through Linux procfs, and captures nextest's
versioned libtest JSON events separately from human stderr. Waited-child resource
accounting includes short-lived children that sampling misses. Reconcile
PID/start-time lifetimes recursively: own CPU plus live child subtrees plus the
larger of waited CPU and observed ended subtrees. Namespace teardown can lose
waited descendant accounting; retain observed work rather than flattening
later intervals behind a transient peak. Expose both waited CPU and the
reconciled sampled estimate, not a mathematically guaranteed lower bound:
non-atomic reads and reaping can overlap, while unseen work can be lost.
External build daemons and unseen orphaned
processes are not attributed. Sample aggregate live RSS, storage bytes and
kernel wait channels, including up to 256 threads per process so a leader
waiting for workers does not hide their I/O waits. Include host pressure only
as explicitly host-wide context.
Persist timestamped samples and test events plus a versioned summary in a fresh
private directory outside the checkout. Low-CPU intervals are diagnostic, not
automatic failure: blocking tests are intentional. Preserve the command's exit
status and bound cleanup of the owned original process group on interruption
and ordinary command exit, even if its leader exits first. Restore signal
handlers even on setup or cleanup failures. Report missing quota visibility;
affinity alone may overestimate container capacity. Retain full samples on
disk, but only metric scalars needed by the summary in memory.
Build metadata always watches the existing build script and
`SOURCE_DATE_EPOCH`. Resolve Git administrative paths through Git rather than
a crate-local `.git/refs/heads`; watch existing HEAD/index/ref/packed-ref
inputs and tracked workspace paths. Use existing parents for deleted tracked
files, reject newline/non-UTF-8 watch paths and bound Git's file inventory.
Exported sources retain unknown Git metadata without a missing-path watcher.
Verify emitted inputs in ordinary and linked worktrees, tracked dirty-state
changes, exports and an actual unchanged warmed Cargo build.
Native runner discovery honors `KVIST_GALLA`, then the current test build's
sibling runner before older installed binaries, so a workspace test exercises
the matching enforcement implementation.
CI provisions native registry/Git material, Cargo extensions and the full/minimal Rust
installations on the host before native tests; test bodies never install them.

Runtime selects available ordinary native registry/Git roots, diagnoses
unusable optional nodes, and creates sandbox-only data links in private Cargo
administration. No default source replacement or empty directory-source view
is emitted. Cargo owns source/checksum checks. Explicit native provisioning
retains its own checks and native writer coordination; runtime takes no
cooperative reader lease or frozen-receipt gate.
Host content remains live, and topology/configuration is re-observed at later
tool boundaries without restart. Preparation labels are not full-content
attestations, acceptance or compliance evidence.
Explicit host execution keeps the System-only registry. The System gate
combines three inputs:

- the per-profile `ProfileSetting` from `[tool_profiles]` (default `Auto` for every
  configurable profile, per `Config::from_parts`);
- a `ToolchainProbe` — `HostProbe` in production, which judges availability against
  the sandbox's filtered read-only `MOUNTED_SYSTEM_DIRS`
  (`/usr`, `/lib`, `/lib64`, `/bin`) rather than the host `PATH`; and
- an optional forced profile from `-p`/`--profile`.

`Generic` is always advertised. A configurable profile set to `On` (or forced by
the CLI) advertises only if its interpreter reaches the sandbox and otherwise fails
startup with `Error::ToolchainUnavailable`; `Auto` advertises only when available;
`Off` never does. `language_available` canonicalises each candidate and ignores any
interpreter whose path ends in `rustup`, so a `rustup` stub named `cargo`/`rustc`
is not advertised as a buildable tool-chain.

Project-language detection (`detect_languages`) is advisory only: it scans root
manifests (`Cargo.toml`, `pyproject.toml`, `package.json`, `go.mod`,
`CMakeLists.txt`, …) and is logged to inform the operator. It never gates what is
advertised — availability does. A setting of `on` for a profile the sandbox cannot
run is treated as an explicit, user-intended request and fails closed, so the model
never receives a tool list that promises a compiler it cannot invoke.

Native discovery tests query `/usr/bin/gcc --version` successfully on the host
and require its first non-empty version line as an exact line in sandbox
output. A shared predicate covers both standalone and combined language trials;
deterministic regression cases cover Ubuntu, Debian and upstream banners,
missing output and mismatched versions. Both Rust CI jobs provision Python,
Node and C/C++ through system packages before native tests; Go and Rust retain
their existing separate host provisioning.

The fixed bin/sbin System PATH is shared from `toolchain` by generic and prepared Rust
environments. Rust preparation keeps its existing shim, optional Cargo-bin and
System directory precedence, then appends missing shared System directories
without duplicates. Profile availability uses read-only standard system
origins without classifying executable names or administrative aliases;
executable fallback searches the fixed bin/sbin
directories. It does not inherit host PATH or add mounts. Synthetic
resource tests cover both optional Cargo-bin branches; the native Node trial
also checks that `/usr/local/bin` survives the actual request/execution chain.

## Failure and recovery

Built-in executors share bounded subprocess supervision. Combined capture
accounts for both output streams before buffering, including fast exits and
final draining. Nonblocking pipes or finite queues keep intermediate storage
bounded. Stdin pumping shares cancellation and wall checks, so a non-reading
runner cannot strand the worker. Each spawned child owns a fresh process group;
error/cancellation/timeout/overflow cleanup signals the original owned group
and independently terminates the retained direct child before reaping it.
An absent or successfully signalled group does not establish direct-child
termination: an unconfined child can change its group membership. Cleanup
never follows that child into the supervisor's own group.
Request construction checks the same cancellation/deadline token while hashing
identity files in 64-KiB blocks. There is no source-file size quota or recursive
workspace inventory. One cooperative preflight guard bounds all stages by the requested
tool wall time, capped at 120 seconds; it never resets on stage transitions.
This replaces the unrelated fixed 30-second allowance that could reject the
first tool on a cold or contended filesystem even with valid resources.
Keep both the original request start and the current stage start so a timeout
distinguishes stage cost from preparation already spent elsewhere. Derive the
diagnostic limit from the effective duration rather than hard-coding its text.
Enumeration/read-link failures are errors, not skipped entries or empty targets.
Writable-scope traversal uses at most eight scoped workers. A mutex owns the
pending directory stack, visited set, charged path bytes and active count;
one atomic entry counter applies across workers. A condition variable wakes
idle workers when children arrive or the last active directory finishes.
Workers wait with finite cancellation/deadline polling. Each worker's exit
guard signals shared stop and wakes waiters, including during unwinding.
All spawn/join results are inspected; any failure prevents request dispatch.
Popped directory paths retain their existing two-representation charge while
active, and aliases share the canonical visited set. Nothing is cached across
invocations or excluded based on directory name.
An internal directory-visit callback permits a bounded rendezvous regression
to demonstrate actual overlapping I/O without depending on machine throughput.
Preflight stage transitions retain the original start instant and cancellation
token and effective budget. Debug start/completion events and timeout errors
expose stages, total/stage durations and budget, not command/environment/output
values. Regressions inject elapsed preparation time without sleeping for an
entire production deadline, check exact boundaries and preserve fresh full scans.
Post-exit retained streams have a finite cleanup window and explicit failure.
No drain reader is detached. Uninterruptible kernel work and genuinely escaped
host descendants are not claimed terminated merely because cleanup was attempted.

Configuration opens use nonblocking no-follow descriptors, regular-file
validation and a bounded read that detects growth. Pure registries advertise
only Generic; language resolution requires executable candidates under mounted
system roots and does not run arbitrary probes or promise every companion tool.

Streaming Markdown buffers incomplete fence openers until a newline arrives.
Consumed block lengths include leading separators. Wrapping preserves grapheme
order and measures terminal cells, carrying indentation onto continuation rows.
History/replay offsets and physical row counts use `usize`; render only the
selected wrapped viewport rather than narrowing offsets to the widget's `u16`.
Replay Down/PageDown advances before clamping. CLI host-turn overrides require
the explicit host-execution flag, even when no prompt is supplied.

- A turn that hits a recoverable, temporal transport error (dropped connection,
  provider timeout, or transient server error) is retried: the worker waits a
  capped exponential `backoff_delay` and replays the turn with a fresh request and
  a larger per-turn deadline, reported to the user via `Event::Note`; a retry that
  exhausts `max_attempts` is surfaced as `Event::Failed`. Cancellation is never
  retried. The worker treats Sav's `ModelFailed` stop as a provider blocker,
  not as unfinished tool work, so continuation cannot reset the retry budget.
- A shared `CancellationToken` (from `sav`) is checked between turns and
  threaded through the sandbox executor, which terminates the process group on
  interrupt; `sav::install_handler` routes Ctrl+C/SIGTERM to a
  cooperative flag so the whole process stays safe.
- A missing or unverified sandbox runner or backend fails closed with an actionable
  diagnostic and never triggers host execution; oversized or non-UTF-8 output is
  truncated and reported rather than buffered unbounded.

## Security and resource design

`sandbox::build_request` assembles a version-one `SandboxRequest` in the
`Authoring` phase, reusing the shared `kvist_galla::protocol` types so
the wire shape is identical to the runner's own statement of the contract.

Identities are honest `sha256:` digests rather than placeholders: `runner` is
the hash of the runner binary bytes, `backend` is the hash of the bwrap bytes,
`toolchain` identifies the system toolchain root, `command` identifies the argv,
`mount_plan` identifies the sorted grants, and `policy` identifies the tool
policy. The runner only re-verifies the backend at runtime, but computing all
of them keeps the request auditable and self-consistent, and `identities.toolchain`
is required to equal the toolchain block identity.

Grants: one read-write `authoring` grant (working directory → sandbox write
root) and one read-only `context` grant per exact regular non-link context file.
Missing/directory/overlapping context sources fail explicitly. No scratch
grant is declared: the runner already mounts a private `/tmp` tmpfs in every
sandbox, so that area serves as scratch and `HOME` points at `/tmp` (a dangling
`HOME` would break tools that write home-relative state). Destinations are
disjoint, so the runner's overlap check passes. Do not recursively inspect
workspace links before dispatch: the child resolves them inside its existing
namespace, where ungranted host paths are absent/read-only. Galla pins explicit
source origins without following links so source selectors cannot add outside
authority; unrelated workspace links are not general preparation blockers.

Network is `Deny` and no Cargo cache is declared, which is what the `Authoring`
phase requires. Resources are bounded well below the runner's maxima.

The sandboxed external-agent session (proposal `sandboxed-external-agents`)
extends these bounds. The writable mount permits direct writes throughout that
mount; `.gitignore` and Copilot tool settings are not exclusions. Secrets,
canonical Kvist artifacts, logs, and control files stay out of the granted
tree; Git administrative state is excluded initially unless deliberately
included in a disposable scope. No host sockets or special files are exposed
through workspace grants. Project hooks, plugins, extension servers, and user
settings are not auto-trusted; the run starts with file/search/shell tools, no
remote MCP or native Copilot delegation. The inference relay binds one approved
upstream and model server-side and allows only `POST /v1/chat/completions`;
it rejects arbitrary authorities, redirects, payload-supplied authorization
headers, and unrelated endpoints. The channel carries only inference, not
arbitrary HTTP, command spawning, or credentials. Provider authentication
and communications are external to Kvist. Interactive permission dialogs or a preapproved headless policy can
only narrow the sandbox grant.

## Terminal UI

Reuse Sav's same-run rollover in the worker and batch paths. Rotate only the
record owned by this run, never select a predecessor by directory age. Keep
forward progress possible without logs by supplying the original task and
operator guidance, without copying prior tool results. The standalone App owns the Skott stats
format used by both terminal hosts.

Startup resolves the selected default or override directory through one
canonical existing-directory validator shared with headless execution, before
terminal setup or tool selection. Markdown rows — answer blocks and reasoning
blocks alike — distinguish the source-bearing first row from explicit
continuation rows; resize replaces only those rows, never subsequent plain
notices. Styled wrapping and clipping use
terminal cells and whole graphemes. Final rendered rows are wrapped after
gutter/list/table decoration, and resized transcript retention remains bounded.
An indivisible glyph wider than the available viewport cannot be made to fit;
this physical limit is not a promise of universal terminal/font behavior.
Code keeps complete highlighted spans for final cell wrapping rather than
clipping tails. Each table cell is split into whole-grapheme chunks and emitted
on successive rows; decoration is wrapped afterward. Streamed reasoning is
buffered like answer text and flushed on the same fence-aware block boundaries
(`next_block_end`): a paragraph ends at a blank line, a fenced block ends at
its matching closer, and blank lines inside a fence are code, never a
boundary. Each complete reasoning block renders through the same
`MarkdownRenderer` as answer text at the content width minus the edge, and the
rendered rows then take the reasoning overlay: the first row of the block
prepends the thinking edge (▌), continuations the bar (│), every span's
background is patched to the reasoning tint, and the row style carries the
muted reasoning foreground so unstyled prose reads muted while bullets,
headings, inline code, and syntax highlights keep their own styling. Code rows
keep the theme's code patch background and their highlighted spans untouched,
so code inside thinking still reads as code. Blank lines are never inserted
inside a reasoning run, so consecutive blocks share one contiguous tinted
strip. Reasoning rows retain their Markdown source on the first row, so
resize, theme switches, and reveal re-render the block at the current width
and theme instead of re-wrapping flattened text; revealed reasoning rejoins
bounded visible retention. Evicted placeholders discard their corresponding
hidden runs so surviving placeholders cannot restore the wrong reasoning.
Wrapped placeholder continuations are explicitly distinct from the first
placeholder row and never consume another hidden run during reveal.
Initial placeholder construction also wraps to the current width with the same
head/continuation distinction, before any resize occurs.
Highlighted code wrapping repeats source-leading whitespace on continuation
rows when it fits; the gutter remains on the first row. Overwide indentation
still requires the explicitly unresolved width/indentation policy decision.

The UI is built with `ratatui` + `crossterm`, following the same line-editor and
theme-detection spirit as the Kvist shell but as a full-screen transcript rather
than a line REPL. `App` holds the transcript (`Vec<TranscriptRow>`), the selected
model, the selected effort, the running flag, the input buffer, a scroll
offset, and a help-overlay flag. Rendering is a pure function of `App` state, so
the transcript model is unit-tested without a terminal. The header persistently
labels actual sandboxed or HOST UNCONFINED scope; model instructions use the
same selected scope. Reasoning collapse retains other rows and restores hidden
reasoning in order.

The transcript and prompt areas are panels with a single top edge (no left,
right, or bottom borders) so each gains a row and a column of content over a
fully boxed panel. Each top edge opens with a two-cell `──` lead before its
title, so the edge reads as a border line; the renderer overlays the full edge
(the lead and the trailing line in the border colour, the title in its own
per-panel style) because ratatui draws a left-aligned title over the border's
opening cells.
Every transcript row is filled to the panel's full inner
width: ratatui's `set_line` only styles cells up to the last span, so the
renderer appends a trailing space span carrying the row's background. All
output defaults to the standard panel background — black in the default `dark`
theme, white in `light` — so the transcript reads as one quiet surface. Two
cues set content apart from it: model reasoning renders as Markdown like
answer text but carries a left edge (▌ first row of a block, │ continuations)
plus a muted tint over the rendered rows, and highlighted code keeps its
gutter/indentation plus the theme's code patch. The prompt echo is distinct by
its bold prompt foreground alone. A scrollbar rides the transcript's right
inner column at all times, sized to the panel's inner height, with a thumb that
encodes the current window (content length, viewport, offset) into the full
transcript, so it adapts to both scrolling and terminal resizes. Resized rows
keep their kind and background.

Theming lives in `tui::theme`: a `Theme` struct supplies every colour the
render layer and each transcript row reads (panels, edges, reasoning, prompt,
notes, stats, scrollbar, menu, and the full `MarkdownStyles` table, including
the code patch). Themes are external, user-editable TOML files, not compiled
Rust — no rebuild is needed to add or change one. `tui::theme::file` owns the
schema (`ThemeSpec`): every colour is an explicit string parsed by
`tui::theme::color` through the `csscolorparser` crate, so a value may be a
CSS Color Module Level 4 name (e.g. `"midnightblue"`) or numeric RGB
(`"#1a1b26"`, `rgb(26, 27, 38)`) interchangeably, and is always resolved to a
fixed truecolor `Color::Rgb`, never a terminal-palette-dependent ANSI name.
Loading validates that every colour is fully opaque and that each style's
foreground differs from its background. Surfaces that paint their own
widget-level background — `panel`, `reasoning`, `scrollbar`,
`menu.selected`/`menu.plain`, and the Markdown code patch — _require_ an
explicit `bg` in the file; inline accents (dim, ok, warn, err, info, accent,
model, spinner, stats, …) are foreground-only because they are always drawn
over one of those already-explicit surfaces.

The two built-ins, `dark` and `light`, live at `skott/themes/*.toml`
and are embedded into the binary (`include_str!`) as the fallback, loaded
through the exact same parser as any user file. A `themes/` directory next to
the resolved `config.toml` (see `tui::theme::file::themes_dir_for_config`) is
discovered when the theme picker opens (re-scanned on every open, so a file
added after startup shows up immediately); a file there named `dark.toml` or
`light.toml` overrides the matching built-in, and any other `<name>.toml`
adds a selectable theme — no rebuild required. The configuration's `theme`
key selects the theme by name (default `dark`) — an unknown name fails at
load — the CLI `--theme` flag overrides it per run, the menu's "Theme" item
opens a picker listing every discovered theme, and Ctrl+S cycles through all
of them in discovery order: each selection re-reads the theme file from
disk, so an edited file applies on the next switch, and existing rows are
restyled in place (prompt rows take the prompt style, everything else gains
the panel background) while answer text, Markdown spans, and code highlights
are left untouched. Reasoning Markdown blocks are the exception: they are
re-rendered from their retained source with the new theme's syntax theme,
tint, and edge, because the reasoning foreground and tint are part of the
block's appearance rather than a row-level patch.

Every rendered frame starts with a full-frame base fill — a borderless block
styled with the theme's panel background and foreground, drawn before any
panel or widget — so no cell can ever fall through to ratatui's
`Color::Reset` and inherit the terminal's own ambient default colour. Earlier
versions left several panels (menu, help, history, replay, stats, header,
prompt, scrollbar) without an explicit background, which is why those surfaces
could render as the terminal's default gray instead of the theme's actual
black; the base fill plus fully-resolved truecolor values close that gap for
good, and a regression test (`every_cell_in_every_overlay_carries_an_explicit_background`
in `tui::render::tests`) asserts every cell in every overlay carries an
explicit background.

Transcript text is pre-wrapped to the panel's inner width (the full terminal
width minus the top edge's column) so no line extends past the visible
area, and tool-call events carry a short description of what applied where
(file, directory, or command). The `wrap` helper splits each source line at
word boundaries and prefixes every continuation line with that line's leading
whitespace, so text blocks keep their indentation in the transcript; an
unbreakable word is hard-split at the width. The help, menu, session-history,
and replay panels render through ratatui `Paragraph` widgets with soft wrapping
(`Wrap { trim: false }`) so long lines (configuration paths, session
summaries, replayed content) wrap inside the panel border instead of being
truncated, and their scroll clamps use the paragraph's rendered line count for
the panel width so all wrapped content stays reachable. Events from `run::start`
are folded into `App` each frame. Ctrl+Enter submits; Enter submits on a blank
line and otherwise inserts a newline. Ctrl+C cancels (or quits when idle),
Esc opens the action menu, Ctrl+H opens help, PageUp/PageDown scroll,
Ctrl+P steps backward through prompt history, and Ctrl+N starts a new session
from anywhere. The ESC menu closes on selection: a history item transitions to
the replay overlay, and "New session" (Enter or `n`) starts a fresh session.
Replay Ctrl+Home/Ctrl+End set the usize offset to zero/the wrapped bottom.
One shared scrollbar drawing helper serves live and replay panels. Replay
reserves the rightmost column, and its row-count helper uses that same content
width for both wrapped header and body. Resize clamps its offset. Live
Ctrl+Home clears following and sets scroll to zero; plain Home remains an
editor motion. Both execution-scope system prompts append the same Markdown
output guidance, without changing authority or claiming universal extensions.
Terminal prompt submissions are bounded at 1,048,576 characters so long briefs
run without interruption.
Session records are named `session-{UTC date-time}-{pid}-{n}` in the log
directory; `Recorder::on_prompt` renames both the journal and the transcript
(via `renameat` against the held directory descriptor, so path substitution
cannot redirect the record) to append a bounded slug of the first prompt's
first words, e.g. `session-2026-10-03T14-22-05Z-4242-1-fix-the-bug.log`, making
transcripts recognisable by their content.
The status bar shows `model | effort | status` and a cancel hint; the prompt line
shows the input with autocomplete-free editing to keep the dependency surface
small.

A live stats bar reports progress without cluttering the transcript. It shows
the output-only generation speed (`⚡ N t/s`, prompt processing and tool time
excluded — the figure comparable to `llama-server`'s per-prompt tokens/sec),
the session-wide average throughput (`avg N t/s`, cumulative provider tokens
over wall clock), context utilization (`ctx ▇▇▇▇▇▇▇░ +P% cur/limit`), cumulative
processed tokens in short units (`123.4k tok`), and elapsed time (`m:ss` or
`h:mm:ss`). The compaction field (`compaction ▁▃▅▇ P%`) appears only while the
live context is past the warm-up threshold, i.e. only when compaction is in
play. Every field is padded to a fixed width so values hold their columns while
magnitudes change. Each stat is derived from `Event::Progress`, and the stats
line is unit-tested without a terminal so the presentation model stays
verifiable.

The compaction bar also carries an ETA (`compaction ...% (in 2m12s)`), forecast
from the context growth rate observed between consecutive progress samples. The
ETA is computed in the presentation layer (`App`), not the transport-facing
`Event`, so the event contract stays stable and the estimate is derived from the
observed event stream. It is shown only while the live context steadily climbs
toward the hard limit (`compaction_progress > 0`), and suppressed when the
context is flat, was just rolled back by a compaction, or grows too slowly to
trust. No speculative or misleading number is ever shown.

## Verification strategy

- Empty prompt is ignored, not submitted.
- A normal nonblank Stop with no tools returns an answer; other zero-tool
  finishes fail.
- A tool that renders outside the write root is rejected before the sandbox; a
  sibling prefix such as `/workspace-evil` is rejected when the write root is
  `/workspace`.
- A shell command matching an operator-configured denylist is rejected before
  the sandbox.
- A missing runner/backend fails closed with actionable prerequisite diagnostics,
  never a host-execution fallback.
- Unrelated workspace links do not trigger recursive preparation refusal;
  native tests establish namespace confinement and explicit origin protection.
- Cancellation during a turn reports `cancelled` and stops the loop.
- Oversized output is truncated and reported, not buffered unbounded.
- Config with wrong `schema_version` or unknown model selector fails to load.
- A System profile set to `on` or forced via `-p` that is not available inside the
  sandbox fails startup with `ToolchainUnavailable`; `auto` advertises only the
  profiles whose interpreter reaches the read-only System/prepared resources, and `rustup`
  stubs are not treated as usable tool-chains.
- Unavailable requested workspace Rust remains diagnostic/unadvertised while
  independent tools continue.
- `detect_languages` reports the project's detected language without gating
  advertisement.
- Deterministic ordering of tool definitions, grants, and identities.
- Preflight fits complete request plus reserve or fails before I/O; compaction
  keeps systems/current goal/newest complete group and never orphans results.
- The rolling summary contains each rolled turn line exactly once, even when a
  tight window forces multiple compaction passes.
- Progress accounting is emitted after every turn with cumulative input/output
  tokens, so the live stats and the compaction ETA update during the session.
- The stats line is empty until progress is reported, then reports speed,
  context, compaction, cumulative tokens, and elapsed time.
- A completed headless run with review enabled starts exactly one fresh review
  session (new transcript, journal, and context) and emits `review_start` and a
  bounded `review_summary`; a non-`completed` run skips the phase with a
  diagnostic note.
- Review policy resolution honors `--review`/`--no-review`/`--review-model`
  over configuration, rejects unknown reviewer model ids before provider I/O,
  and keeps `write_file`/`edit_file` out of the assess-only tool definitions.
- A review failure under `on_failure = "warn"` preserves the implementation
  disposition and exit status; under `"fail"` the process exits unsuccessfully
  after the report.
- An unparseable reviewer report degrades to `report_parsed: false` with the
  raw narrative and never fails the run.

## Security posture

- No per-action prompts: authority is established once in configuration.
- Fail closed: a missing or unverified sandbox runner/backend never triggers host
  execution.
- Untrusted inputs (config, tool arguments, subprocess output) are validated for
  schema and bounds; argv entries are NUL-free and bounded; the request size is
  bounded before parsing.
- Environment values passed to the sandbox are a small allowlist; dangerous
  names (`LD_*`, `GIT_*`, `CARGO_*`, proxies) are not forwarded.
- Arguments and output values are hash-only in the operational journal.
  Private transcripts may contain sensitive text; logging can be explicitly
  disabled in interactive mode, never headless. Neither file is maerg evidence.
- The denylist and write-root enforcement are tested so a regression cannot
  silently widen authority.
- The review phase is advisory and reuses the closed sandbox request; assess-only
  mode withholds the native write tools, and review reports are never canonical
  evidence, compliance decisions, or acceptance receipts.
