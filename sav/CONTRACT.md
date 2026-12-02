<!-- kvist-contract-version: 1 -->

# Sav Contract

## Native Cargo source mode

Native Cargo cache source mode follows ADR 0020.
`offline_rust::{wrapper,workspace_wrapper}` force offline native Cargo resolution
without default `source.*` overrides; protected `wrapper` retains `--locked`.
Only deliberately staged `/rust/runtime/vendor-config.toml` adds explicit export
configuration. `INITIALIZE` initializes private rustup state as before and private
Cargo administration at `${CARGO_HOME:-/tmp/cargo-home}`, linking present
`/rust/cargo-registry` and `/rust/cargo-git` data mounts at `registry` and `git`.
The caller supplies a trusted private writable sandbox-native CARGO_HOME (default
scratch path) and read-only data mounts. Host configuration/credentials are not
read or copied. Existing operator/model paths cannot select data grants.

## Workspace Rust wrappers (ADR 0019)

`offline_rust::workspace_wrapper(RustTool)` supplies fixed runtime
selection and native Cargo/Clippy `--offline` resolution with no injected
`--locked`. Caller arguments remain literal and may explicitly request locked
resolution. `offline_rust::wrapper` retains locked semantics for protected
consumers. Neither wrapper grants installation, networking or host write access.
Workspace wrappers call the host-provided read-only launcher at `/rust/rustup`;
protected wrappers retain their `/usr/bin/rustup` path.

## Resilience delivery

The native runtime provides shared, bounded stream/action/observation resilience.
Detection is operational advice, never tool authorization or task acceptance.
Sav's native driver permits two autonomous corrections per prompt; the next
detected stall ends explicitly. Guidance cannot replenish corrections.
Protected hosts using shared detectors and trackers own their continuation
policy.
Duplicate proposals in one assistant batch consume at most one correction.
Observed relevant progress clears local streaks, not spent corrections;
successful no-op output does not. A new human prompt starts a fresh allowance.
Hosts retain their broker, effect execution and canonical evidence ownership.

Streaming detection checks answer and supplied reasoning separately. A
repetitive attempt remains provisional, contributes to resource accounting and
cannot execute tools. Correction preserves the original goal and completed
results without increasing output allowance or changing sampling parameters.
Diagnostics state what was detected, what remains known and the next safe
action; uncertain effects require reconciliation rather than automatic replay.
Opaque external-agent output is not native tool evidence, and unsupported
steering/replay capabilities are disclosed rather than emulated.

## Shared native runtime API (ADR 0015)

`ModelContextExceeded` is not retryable against the same request. Native hosts
can opt into rollover: a fresh conversation keeps the original task and
latest operator guidance, and may link its exact predecessor. It does not
copy tool results or create a new task allowance. `ModelTurn` reports optional provider timings.
Progress distinguishes observed context from an estimate of the next request.

### Operational diagnostics and stopping causes

`BudgetResource` is a stable snake-case enum: `WallTime`, `ModelTokens`,
`Turns`, `ModelAttempts`, `Context`. `StopReason` is an adjacent-tagged
`{kind, resource}` enum: `Completed`, `NoWork`, `Cancelled`, `Limit(resource)`,
`Stalled`, `Failed`, `GuidanceRequired`, `ModelFailed`. `ModelFailed` identifies
a terminal model transport failure, independently of unfinished tool work.
`RunSummary::stop_reason: Option<StopReason>` records the
observed terminal cause (`None` before an entered run resolves);
`Event::PromptEnd` includes `reason` alongside its existing flags.
`Error::RunBudget` carries the typed resource, not just prose. The first
observed interruption/failure is frozen before cleanup. Later cleanup errors
remain failures with both causes, but later deadlines cannot relabel earlier
cancellation. Missing process status is not evidence of OOM.
`Error::Cancelled` preserves explicit cancellation through host channel and
model adapters without disguising it as a transport failure.

`ToolFailureCategory` distinguishes `InvalidRequest`, `Denied`, `Prerequisite`,
`Timeout`, `OutputLimit`, `Cancelled`, `ProcessExit`, `Unobserved`, `Stalled`.
`EffectCertainty` distinguishes `NotExecuted` from `MayHaveEffects`.
`RecoveryAction` distinguishes `ReviseRequest`, `InspectState`,
`FixPrerequisite`, `ReduceOutput`, `ReviewLimits`, `StopAndReconcile`.
`ToolFailure` carries `category`, `effects`, bounded printable `message`,
`recovery`, and `next_step`; `Event::ToolFailure` carries description/name and
that failure. Known refusals are not executed; dispatched failures and missing
status may have effects. No failure classification authorizes replay.
`Error::ToolPrerequisite {tool, reason}` explicitly reports an approved local
resource unavailable before dispatch; generic I/O errors cannot claim that
certainty. Missing prerequisites stop for host repair without automatic
downloads or authority growth.
`Recorder::tool_failure` defaults to a durable notice; required diagnostic
failure stops later effects. Hosts apply their own redaction before exposing
untrusted diagnostics.

Every entered run attempts terminal presentation and terminal recording,
including error returns, and publishes final known/unknown usage provenance.
A failed required streaming callback never permits fabricated complete-turn
recording. Claimed guidance retains actual context-delivery or drop state,
including when a required recorder fails; presentation of its final state is
attempted independently, without claiming the failed journal is complete.
Final control notices are idempotent and may repeat after evidence failure.
Terminal presentation errors remain explicit returned errors even if the
earlier execution snapshot was successfully recorded; no correction record or
presentation acknowledgement is fabricated.
Productive native defaults and existing grants remain unchanged.

### Progress-aware tool protection

`sav::loop_detection` exposes `ToolLoopTracker`, `ToolLoopReport`,
`ToolLoopKind` and `ProgressEvidence`. `propose(intent, repeatable)` checks
effect recurrence without executing it. `observe(intent, outcome, repeatable,
progress)` records a completed or refused proposal and checks bounded repeated
observations, failures and cycles. History retains 128 fingerprints, cycles
up to 32 actions. Reports contain kind, period and copies, never tool output.
`feedback(step)` and `exhausted_message()` explain preserved work and safe
reconciliation without changing sampling or granting tools.
`is_new_observation(intent, outcome)` identifies an unseen successful complete
observation without calling it a mutation. Hosts may retain generation continuity
between accepted tool turns using `StreamLoopDetector::observe_turn_while`;
clear that continuity on new observations or validated state changes, not
successful no-op claims. The explicit generation exception also disables this
continuity inspection.

`ProgressEvidence::None` makes no state-change claim; `StateChanged` is a
host-validated revision change, not a command's assertion of success.
`ToolExecutor::progress(intent, outcome)` defaults to `None`; hosts may supply
validated evidence. New complete observations permit useful pagination/rereads.
Repeated reads execute before comparing actual output, so changed bytes are
never hidden by argument-only suppression. Success alone cannot clear history.
State changes clear local recurrence, not the prompt's spent correction budget.
Generation and tool stalls share that budget. One assistant batch gets at most
one intervention; remaining proposals receive paired not-executed results
before a real opportunity to respond.

### Generation resilience API

`sav::loop_detection` exposes `StreamLoopDetector`, `RepetitionReport`,
`RepetitionChannel` (answer/reasoning), `RepetitionUnit` (words/characters),
`RecoveryBudget` and `RecoveryStep`. `observe(&ModelStreamEvent)` incrementally
returns a repetition report; `finish(&ModelTurn)` flushes trailing tokens and
checks complete/unary output. Reports contain channel, unit, period, copy count
and token-identity percentage, not model text. Public report fields are
`channel`, `unit`, `period`, `copies` and `similarity_percent`; enum variants are
`Answer`/`Reasoning` and `Words`/`Characters`, serialized in snake case.
Tool arguments are not prose
and are not inspected by this detector.

`observe_while(event, predicate)` and `finish_while(turn, predicate)` are the
control-responsive equivalents. They poll at most every 256 Unicode scalars;
a false predicate permanently interrupts that detector and yields no report.
Hosts recheck cancellation, steering and limits before presenting or accepting
output. Convenience `observe`/`finish` use an always-open predicate.
Unknown generation reservations stay charged; known usage may increase the
debit beyond that reservation and is never ignored or refunded to escape a
configured allowance.
Completed length retries and responses superseded by steering also contribute
to cumulative provider progress. Any dispatched attempt without usage makes
that cumulative accounting unavailable. Human guidance arriving while a
correction notice is recorded is delivered alongside the recorded correction,
not by spending and silently dropping that correction.

`RecoveryBudget::take()` returns at most two numbered steps; it has no reset
operation. Steps carry `attempt` and `limit` (two). Hosts keep it outside
compactable conversations. `RepetitionReport::feedback(step)` and
`exhausted_message()` generate
bounded corrective feedback without copying untrusted output or authorizing
tools. `sav::Error::RepetitiveGeneration` carries the report across transports.
Hosts cancel only the provider-operation token and discard that proposal.

`NativeRuntime::with_generation_loop_detection(false)` is an explicit
host-owned exception for intentional repetitive output. It does not disable
tool protection, grants, recording or resource limits. Operational configuration
surfaces are delivered in phase 4; native detection defaults on.

`sav::runtime` exposes `AgentSession`, `ModelIdentity { id, model }`,
`ContextManager`, `RetryPolicy`, `NativeRuntime`, `RunLimits`, `RunSummary`,
`ToolOutcome`, serializable `Event`, and a narrowly scoped runtime `Error`.
`ToolExecutor`, `EventSink` and `Recorder` are host interfaces: no executor,
policy, selected model configuration, terminal or application task type is
provided. Hosts declare descriptions and repeatable observations; those do not
authorize effects or permit automatic tool replay. Required recorder errors
stop execution before subsequent effects. `Recorder::model_event` receives
each provisional `ModelStreamEvent` fallibly before presentation, so a
host-owned live journal can retain partial progress without authorizing it.

`NativeRuntime::run_controlled` takes a cloneable `ControlMailbox` capability.
`steer` requires an active run; `submit` atomically classifies idle submissions
as tasks and running submissions as guidance. The pending mailbox has at most
32 messages and 1 MiB of text; tasks are at most 1 MiB and guidance 64 KiB each.
IDs are monotonically increasing, run-owner-local `GuidanceId`s. `edit` and
`withdraw` succeed only before claim. Delivery preserves submission order,
conversation grouping, original goal, observed effects, wall/token charges
and effect-repeat protection. Delivery renews generation attempts. Interrupted provider
partials are provisional and never executable. Remaining stale calls receive
explicit not-executed results before guidance is appended.

Correlated `GuidanceNotice` states are accepted, claimed (interrupting),
delivered, withdrawn or dropped. Delivery means appended to model context,
not provider acknowledgement or successful task completion. The recorder
persists delivered state before the next provider request. Shutdown closes the
capability, discards pending work and prevents subsequent context delivery.
Guidance never becomes a replacement task when a prompt ends.

Low-level host loops may use `begin_run`, `claim`, `withdrawals`,
`dispatch_ready`, `deliver_if_open`, `finish_if_idle`, and `end_run`; the host
then owns recording and delivery obligations. `finish_if_idle` linearizes final
completion against simultaneous submission. `Operation::start` supplies a fresh
provider-only cancellation token which mirrors prompt cancellation, shutdown
and pending guidance within a 10-ms polling interval; it never resets the
prompt token. Executing effects must use the prompt token instead.
`validate_turn` checks complete finish classification and bounded, unique tool
proposals without authorizing them.

`NativeRuntime.max_turns: Option<u32>` defaults to `None`; `with_retry`
accepts either a positive cap or `None`. `RunLimits.wall_time:
Option<Duration>` and `max_tokens: Option<u64>` default to `None`; supplied
values must be positive, and wall time must fit the monotonic clock.
`response_reserve` remains bounded and mandatory. Limits apply to one task,
not the conversation. Delivered guidance renews only the unattended turn and
generation-attempt allowances. Explicit whole-task wall/token accounting and
effect-repeat protection persist. `MAX_TURNS = 500` remains the conservative
host/review policy bound, not a sandboxed runtime ceiling.
`ContextManager::compactions()` and `Event::Progress.compactions` report
successful context reductions across that manager's lifetime.
`AgentSession::prepare_request` returns the fitted request and optional
compaction metadata and retains the fitted conversation only on success.
Preflight also compacts before exceeding the shared transport's 1024-message
bound, even when a large token window has not reached its warm-up threshold.

`ModelTurn.timings` may include `ModelTimings.prompt_eval_tokens` and
`generation_tokens` in addition to the elapsed phase times and cached input
count. Llama-server's phase counts represent actual evaluation, not the full
context; missing optional measurements remain `None`. These are observations,
not replacements for usage or enforcement counters.

## Shared registry configuration (ADR 0015)

`sav::registry` owns the canonical schema-one TOML registry. Its root contains
`schema_version = 1` and named `[profiles.NAME]` tables. A profile has `enabled`
(default true), separate `advertised`, `tested`, and `policy_enabled` capability
lists (default empty), and a `[profiles.NAME.backend]` table. Backend `kind`
is `native` (shared local provider, `base_url`, `model`, optional native limits)
or `external-agent` (typed provider, literal `executable`, structured `arguments`,
and optional `model`). Unknown fields, duplicate names, invalid bounds, inline
credentials, and non-numeric/non-loopback HTTP endpoints fail closed.

`RegistryPaths` resolves complete named definitions, explicit then project
then user; missing optional project/user files are ignored, malformed files are
not. An explicit file must exist. Default user storage is
`$XDG_CONFIG_HOME/sav/registry.toml` or `$HOME/.config/sav/registry.toml`;
project storage is `.kvist/providers.toml`. Resolution never probes a process,
endpoint, loaded model or executable. `ResolvedProfile` pins the selected name,
complete typed profile, source path and content digest. Disabled profiles cannot
be selected. Registry parsing and resolution never authorize execution.

`NativeModel` is also the parser/validator for frontend-local explicit native
overrides. `LocalModelProvider` is the shared local provider identifier.
`NativeModel::transport` constructs bounded native transport; external agents
cannot produce one. Persistence validates the complete registry and atomically
replaces a bounded regular non-link file. Explicit setup shares discovery and
qualification, discloses host authority and possible billing, and persists no
credentials. Forced failed qualification does not mark a capability tested.

Registry files are at most 64 KiB and contain at most 128 profiles, including
the resolved union. Names use 1–128 ASCII letters/digits or `.`, `_`, `-`, `:`.
Each capability list contains at most 32 unique identifiers with the same
syntax. Native model IDs are nonblank, control-free ASCII strings of at most
256 bytes, sharing the direct request validator. Catalog discovery does not
confer authority on them.

Native optional fields are `context_limit` (2–1048576), `response_reserve`
(1–1048576, less than configured context), `deadline_secs` (1–86400, default
7200, clipped by the caller's remaining deadline), `max_attempts` (1–32, default 3), `retry_base_delay_secs` (default 2),
`retry_max_delay_secs` (default 30, at most 3600 and at least the base delay),
and `cadence_timeout_secs` (0–600, default 30; zero disables the watchdog).
The endpoint defaults to numeric-loopback Ollama port 11434 or llama-server
port 9931. Construction and validation perform no network I/O.

External providers are `copilot`, `gemini`, `claude`, `llama-cli` or
`custom-script`. Executables are nonblank, control-free strings of at most
4096 bytes. At most 128 literal arguments, each at most 16384 bytes and
NUL-free, are stored; credential-bearing flags/values are refused. An optional
external model is a nonblank, control-free UTF-8 string of at most 1024 bytes.
`command_spec` substitutes
`{prompt}`, `{model}`, `{cwd}`, and `{reasoning_effort}` once; an entire
`{context_files}` argument expands into separate paths. Inserted values are
not interpreted again. Rendered argv is bounded to 256 entries and 2 MiB, with
a 1 MiB prompt bound. Returning a command specification never executes it.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Boundary and ownership

- **Component ID:** `sav`
- **Contract IDs:** `sav.library/v1`, `sav.cli/v1`
- **Owner:** standalone `sav` crate
- **Consumers:** Kvist and other embedding Rust applications; standalone CLI
  users

The component owns reusable prompt, command, profile, supervision, model
transport, capability, loop, broker, execution-backend interface, and runtime
event mechanisms. It does not own embedding-host roles, task state, policy
decisions, grants, approved resources or credentials, promotion, or canonical
compliance evidence.

## Provided interfaces

The public mechanisms below accept host-selected authority and propagate
bounded, explicit outcomes without owning application policy.

### Live diagnostic journals and private controls

Record serialization itself stops at the 64-KiB line bound. Invalid initial
metadata is rejected before creating a file, so it cannot consume a no-clobber
run identity. Serializable application events must also fit the JSON parser's
default nesting bound; validation failure does not append partial bytes.

`run_supervised_observed` supervises one opaque external-agent command with a
caller-supplied cancellation token and a fallible per-stream bounded-byte
observer, retaining bounded captured output. It requires `max_retries = 0`:
unknown external effects must not be replayed. The existing supervisor still
owns process-group cleanup, deadlines and output limits. This API is a process
mechanism, not isolation; the embedding host must explicitly choose an
acknowledged host command or an approved enforcement command. Observer failure
terminates and reaps the process and remains an error. External process output
does not become native tool intent and cannot mint task approval.
`CommandSpec::without_env` removes named inherited variables in the
supervised child only, without modifying the parent environment.

`sav::observation` exposes `RunJournal`, `JournalFollower`, `JournalRecord`,
`ControlServer`, `ControlRequest`, `ControlAction`, `ControlReply` and
`send_control`. Journals are private no-clobber regular files. Each newline
delimited JSON record has `schema_version: 1`, one stable `run_id`, a contiguous
one-based `sequence`, and a JSON object `event` with a string `type`. The writer
creates `run_start` and explicitly finishes with `run_end`. Records fit 64 KiB,
each segment fits 64 MiB, and IDs fit 128 ASCII identifier bytes.
The initial path is stable; successive files append `.part-NNNNNN` to its
filename. A reserved `journal_segment` event links the next segment by index,
preserving run identity and sequence. Followers opened at the initial path
cross these links using the held directory, reject missing/invalid segments,
and report an incomplete run until `run_end`. Total disk usage is not capped;
disk errors remain terminal before subsequent effects.
`record` appends; `checkpoint` synchronizes before effects; `finish` synchronizes
a terminal disposition. Failed writes poison the writer. Dropping it does not
invent a terminal result or imply absent effects.

Followers hold a non-following regular-file descriptor, retain at most one
64-KiB partial line and return at most 256 records per poll. An incomplete
trailing line is pending, not malformed until the caller declares end of input.
Unknown versions, sequence gaps, mixed run IDs, malformed records and data after
the terminal event fail explicitly. EOF alone is not successful completion.
Replaying diagnostics never executes recorded actions.

Controls use a process-owned Unix socket inside a fresh private temporary
directory. The socket path is an explicit local control capability, separate
from the journal path. Socket messages are newline-delimited strict version-one
JSON requests with positive numeric `id` and tagged `action` (`cancel` or
`guide` with nonblank UTF-8 `text`, at most 16 KiB). Requests/replies fit 20 KiB;
individual I/O waits and the complete exchange are bounded. The host's handler
decides whether an operation is allowed and returns an acknowledgement
(`queued`, `cancellation_requested` or `rejected`), never a claim of delivery.
Guidance delivery is a later journal event. Socket errors and malformed input
do not invoke the handler. The owner closes and joins its listener on drop;
observer/client loss cannot terminate the run.

### Additional runtime and transport mechanisms

Bounded metadata GETs and unary inference allow response headers to arrive
within the complete caller request deadline. Only streaming inference applies
the configured `slot_allocation_timeout` header watchdog (default 15 seconds).
`SlotAllocationTimedOut` means HTTP response headers were not received within
that watchdog; it does not observe or prove provider slot exhaustion. Overall
deadline and cancellation still bound every I/O stage. The transport performs
one request; the embedding host owns safe retries.
Premature HTTP-framing EOF is `ModelTransportIo` with `UnexpectedEof`; invalid
complete framing/payloads remain malformed responses. Well-formed stream error
records return `ModelProviderStreamError`; the recognized llama-server
grammar-stack failure returns `ModelProviderGrammarError`. Neither exposes the
provider's raw error text or opts in to same-request transport retries. Partial
stream events are provisional and never constitute a complete executable turn.

The shared runtime boundary described in ADR 0015 separates registry,
native-loop, external-agent and observation interfaces. Registry facts and
resolution belong to Sav; application role bindings and authorization do not.
Run events are bounded, versioned diagnostic observations, never approval or
canonical compliance evidence. Observers have no effect authority; controls
require an explicitly granted private capability. Native hosts supply their
own tools, execution and recorders; a refusal never selects another executor.
Exact exported Rust APIs and CLI grammar are documented alongside delivery.

### ACP v1 session API

The ACP session backend is a parallel external-agent path, distinct from
`ModelTransport` and from the opaque host-acknowledged runner. It drives ACP v1
turns against an external agent in the effect scope selected by the embedding
host. Sav does not select or substitute that scope, provider, or model. It
negotiates `initialize` v1, opens a session in the selected cwd with an empty
MCP-server list and no client
filesystem, terminal, or MCP capabilities, sends prompt turns, and maps agent
output, reasoning, reported usage, plans, tool updates and stop reasons into the common journal event
stream. It uses bounded newline-delimited JSON framing and numeric response-ID
correlation. Protocol output and stderr stay separate; the host owns
process-group cleanup. Sav advertises no host filesystem or terminal
callbacks and denies unsupported reverse requests. It owns no workspace grant,
no inference channel, and no host credentials: the embedding host supplies the
run-scoped inference-only channel and the cancellation capability. ACP output
is bounded and untrusted; it is mapped into the journal, never treated as
native tool intent or as authority for an effect. Cancellation and mandatory
recording failure both tear the session down through the host-owned
process-group cleanup. ACP is in public preview; the host must pin and qualify
the CLI/protocol pair before enabling it. Sav surfaces unsupported
capabilities rather than assuming them.

#### Rust declarations

The following interface is exported by `sav::acp`. `sav::Result<T>` is
`std::result::Result<T, sav::Error>`, and the host creates and signals a
`sav::CancellationToken` with `new()` and `cancel()`.

```rust,ignore
use std::{io::{BufRead, Write}, path::Path, time::Instant};
use sav::{CancellationToken, Result};

pub fn run_session(
    reader: impl BufRead,
    writer: impl Write,
    request: SessionRequest<'_>,
    record: impl FnMut(AcpEvent) -> Result<()>,
    cleanup: impl FnOnce() -> Result<()>,
) -> Result<AcpStopReason>;

pub struct SessionRequest<'a> {
    pub cwd: &'a Path,
    pub prompts: &'a [&'a str],
    pub expected_model: Option<&'a str>,
    pub deadline: Instant,
    pub cancellation: &'a CancellationToken,
}

pub enum AcpStopReason { EndTurn, MaxTokens, MaxTurnRequests, Refusal, Cancelled }

pub struct AcpPlanEntry {
    pub content: String,
    pub priority: &'static str,
    pub status: &'static str,
}

pub enum AcpEvent {
    Output { text: String },
    Reasoning { text: String },
    Context { used: u64, size: u64 },
    Usage { input_tokens: u64, output_tokens: u64, total_tokens: u64, cached_input_tokens: Option<u64> },
    Plan { entries: Vec<AcpPlanEntry> },
    ToolCall { id: String, title: String, status: &'static str },
    ToolCallUpdate { id: String, title: Option<String>, status: Option<&'static str> },
    RequestDenied { method: &'static str, tool_kind: Option<&'static str>, reason: AcpDenialReason },
    Stop { reason: AcpStopReason },
}

pub enum AcpDenialReason { PermissionPolicy, NoOneTimeRejection, UnsupportedMethod }
```

`reader` carries agent stdout and `writer` carries agent stdin; the host
keeps stderr separate. The cwd must be an absolute UTF-8 sandbox path,
at most 4096 bytes, without `..` components or control characters.
Supply one to 64 nonblank text prompts without NUL. Each encoded request
must fit the frame limit. All prompts are supplied before `run_session`;
the call does not expose a live prompt or steering handle.

While `session/new` is pending, passive command, mode, configuration,
session-info and usage notifications are accepted without being emitted.
Text `agent_message_chunk` notifications are also accepted as startup
messages, not emitted as prompt output.
All must refer to the session returned by `session/new`. Other updates during
setup, and any session update during `initialize`, fail closed.
When an explicit model is supplied, a conflicting `models.currentModelId` or
active model configuration option is an error, not permission to substitute
another model. An agent need not implement model reporting.

The host must provide I/O and a synchronous recorder that return within the
shared deadline and unblock on cancellation. Sav checks both conditions at
I/O and observation boundaries but cannot interrupt arbitrary blocking I/O
or callbacks. `cleanup` runs once after Sav drops its stream handles, even
when input validation, protocol, or recording fails. On host cancellation
during a dispatched prompt, Sav attempts one ACP `session/cancel`
notification with the open `sessionId` and no request ID, before handing off
teardown. This is not a cancellation acknowledgment: the host must still
enforce bounded process shutdown. There is no notification during setup or
before a prompt, and no retry, next prompt or backend fallback after
cancellation. Keep the writer usable for this last notification, bounded by
the shared deadline; report a delivery failure without retrying it.
`sav::Error::Cancelled` means host cancellation;
`sav::Error::AcpSessionTimedOut` means the deadline elapsed;
`sav::Error::AcpSession { reason }` covers invalid input and protocol/I/O
failures. Recorder errors are propagated. `sav::Error::AcpCleanup { session,
cleanup }` preserves the cleanup error (`Box<sav::Error>`) and any preceding
session error (`Option<Box<sav::Error>>`). Earlier observations are not
retracted when the session fails.

#### Wire and observation records

The wire protocol is ACP version 1 over JSON-RPC 2.0. Only one client request is
outstanding; replies must echo its numeric ID and carry either `result` or
`error`, not both. An update is a `session/update` notification without an
`id`, with the matching `sessionId`. Except for the setup notifications
described above, updates are accepted only while a prompt is pending.
During a prompt, valid reverse requests with an integer or bounded string ID
are denied on the wire without ending or replaying the prompt. For
`session/request_permission`, the session and tool identity must be valid; Sav
selects only a unique-ID `reject_once` option, or returns `-32602` if there is
no such option. If already cancelling when handling a valid permission request,
Sav sends the `cancelled` outcome instead. Other reverse methods receive
`-32601` (`Method not found`). Sav never grants permission, remembers a
decision, or executes a callback. Reverse requests during setup, malformed
requests, wrong IDs, unknown update kinds, nontext agent output and wrong
session identities fail closed. Well-formed, unrecognized `_` extension and
`$/` protocol notifications are ignored, including during setup. They get
no response and still count toward the existing frame and traffic limits.
Baseline informational
updates do not produce observations. Session and tool IDs must be nonblank,
control-free and at most 256 bytes. A tool update must refer to a previously
observed tool call; duplicate tool-call IDs fail closed.
Frames are newline-delimited (LF or CRLF), at most 64 KiB excluding the
terminator, with at most 4096 received frames and 4 MiB of traffic per
connection across both directions, including framing.

`AcpEvent` implements `serde::Serialize` as an object with a `type` string
and a `data` object.
Observations are delivered in wire order. The supported projections are:

| Wire input | Serialized event `type` | `data` example |
| --- | --- | --- |
| `agent_message_chunk` with text `content` | `acp_output` | `{"text":"Ready."}` |
| `agent_thought_chunk` with text `content` | `acp_reasoning` | `{"text":"Checking context."}` |
| `usage_update` while prompting | `acp_context` | `{"used":128,"size":4096}` |
| Prompt result with optional ACP token `usage` | `acp_usage` | `{"input_tokens":100,"output_tokens":28,"total_tokens":128,"cached_input_tokens":null}` |
| `plan` with `entries` | `acp_plan` | `{"entries":[{"content":"Inspect the note","priority":"medium","status":"in_progress"}]}` |
| `tool_call` with `toolCallId`, `title` and optional `status` | `acp_tool_call` | `{"id":"read-1","title":"Read note","status":"pending"}` |
| `tool_call_update` with `toolCallId` and optional `title` and `status` | `acp_tool_call_update` | `{"id":"read-1","title":null,"status":"completed"}` |
| Denied reverse request | `acp_request_denied` | `{"method":"session/request_permission","tool_kind":"edit","reason":"permission_policy"}` |
| Prompt result with `stopReason` | `acp_stop` | `{"reason":"end_turn"}` |

Empty output produces no event; nonempty text is split as needed into
UTF-8 chunks of at most 8 KiB. Plans have at most 64 entries with content
bounded to 128 bytes, priority `high`, `medium` or `low`, and status `pending`,
`in_progress` or `completed`. Tool titles are bounded to 1024 bytes. Tool
status is `pending`, `in_progress`, `completed` or `failed`; an omitted
initial status is `pending`, and missing update fields serialize as `null`.
Stop reasons are `end_turn`, `max_tokens`, `max_turn_requests`, `refusal`
and `cancelled` in both ACP and event JSON. Only `end_turn` advances to
another supplied prompt. Other recognized stops are recorded and returned as
`Ok(reason)`, not host acceptance.

The sink must redact untrusted strings (including across chunk boundaries)
before publication. No raw tool inputs, outputs, locations, or arbitrary
extension metadata are passed to it. Denial observations contain an
allowlisted standard method name or `unknown`, the denial reason, and the
standard tool kind reported in the permission request, if recognized.
Unreported or unrecognized kinds are `null`. Denials never contain request
IDs, titles, paths, or payloads.
Context updates describe window
occupancy, not cumulative prompt tokens. Optional token usage is emitted
before the corresponding stop; missing usage is not synthesized. Neither the driver nor its events grant
tool, filesystem, terminal, or MCP authority. This interface does not launch
an agent, select a profile, or qualify an executable.

#### Scripted session example

For cwd `/work` and prompt `Inspect the note.`, Sav writes the following
requests with the respective peer responses from the Rust example below
interleaved. The numbers are illustrative request IDs; an interactive peer
echoes the IDs it receives. Compare parsed JSON rather than field order.

```jsonl
{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false,"auth":{"terminal":false}}}}
{"jsonrpc":"2.0","id":2,"method":"session/new","params":{"cwd":"/work","mcpServers":[]}}
{"jsonrpc":"2.0","id":3,"method":"session/prompt","params":{"sessionId":"note-session","prompt":[{"type":"text","text":"Inspect the note."}]}}
```

A deterministic consumer can preload peer frames with `Cursor` and capture
outgoing frames with `Vec<u8>`. No filesystem access, real agent or model is
needed. Each JSON object in `peer` is a separate line; preserve the final LF.

```rust
use std::{io::Cursor, path::Path, time::{Duration, Instant}};
use sav::{CancellationToken, acp::{AcpEvent, AcpStopReason, SessionRequest, run_session}};

fn main() -> sav::Result<()> {
    let peer = r#"{"jsonrpc":"2.0","id":1,"result":{"protocolVersion":1,"agentCapabilities":{},"authMethods":[]}}
{"jsonrpc":"2.0","id":2,"result":{"sessionId":"note-session"}}
{"jsonrpc":"2.0","method":"session/update","params":{"sessionId":"note-session","update":{"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":"Ready."}}}}
{"jsonrpc":"2.0","id":3,"result":{"stopReason":"end_turn"}}
"#;
    let cancellation = CancellationToken::new();
    let mut sent = Vec::new();
    let mut events = Vec::new();
    let mut cleanup_count = 0;
    let reason = run_session(
        Cursor::new(peer.as_bytes()),
        &mut sent,
        SessionRequest {
            cwd: Path::new("/work"),
            prompts: &["Inspect the note."],
            deadline: Instant::now() + Duration::from_secs(30),
            cancellation: &cancellation,
        },
        |event| { events.push(event); Ok(()) },
        || { cleanup_count += 1; Ok(()) },
    )?;
    assert_eq!(reason, AcpStopReason::EndTurn);
    assert_eq!(events, [
        AcpEvent::Output { text: "Ready.".into() },
        AcpEvent::Stop { reason },
    ]);
    assert_eq!(cleanup_count, 1);
    Ok(())
}
```

For a failure case, change the last peer reply ID without changing the
request. Expect `Error::AcpSession`, no stop event or replay, and one cleanup
call. For a tool observation, use the same `session/update` envelope and set
`params.update` first to `{"sessionUpdate":"tool_call","toolCallId":"read-1",
"title":"Read note"}` and then to `{"sessionUpdate":"tool_call_update",
"toolCallId":"read-1","status":"completed"}`.

### Direct transport, offline Rust and CLI

`DirectModelTransport::loaded_model` reads `/props` for standalone llama-server
identity (`model`, `model_alias`, then `model_path`). Router-mode properties
trigger read-only `/models` discovery, returning an actually loaded entry's
`id`, never an unloaded/loading entry or the router alias. Both requests share
the caller's deadline and cancellation; responses are bounded to 1 MiB and
catalogs to 128 entries. Returned identifiers are nonblank, control-free and
at most 256 bytes. Ollama continues to use `/api/ps`.

`sav::offline_rust` supplies `INITIALIZE` (a shell fragment for private
`/tmp/rustup-home` settings and read-only `/rust/rustup-home/toolchains`
registrations), the closed `RustTool` enum and `TOOLS`, plus `wrapper(tool)`.
Callers stage returned scripts read-only at `/rust/runtime`, initialize before
effects and mount validated installations and native Cargo data at `/rust/*`. Unknown
names are not exposed by `TOOLS`; the caller is responsible for using that
closed set. No host discovery, installation, shell execution or grant decision
is performed by this module. The typed executable set prevents interpolation
of untrusted script fragments.

Cargo/Clippy use `/rust/runtime/vendor-config.toml` only when the caller
deliberately stages explicit export configuration. The caller must validate it
as source-replacement-only configuration, retarget its directories to approved
read-only sandbox export views and mount it read-only. Absence uses native Cargo
registry/Git sources; Sav never emits a default vendor replacement.

Optional host-owned `KVIST_CARGO_WORKDIR` selects the Cargo build-view directory;
`KVIST_COMPONENT_BUILD_DIR` maps source argument paths in that view back to
`/workspace/component` for compiler/doc/formatter tools. Callers must provide
validated sandbox-native directories; neither variable grants filesystem access.

The Rust library exposes bounded prompt acquisition, command-template
rendering, typed supervision policy and attempt context, supervised host
execution, named profile storage and setup operations, provider-neutral model
messages/turns, and local direct transports.

The standalone `sav` CLI provides:

- `setup [--registry PATH] [--force]` for shared profile qualification and update;
- `registry [--registry PATH] [--profile NAME]` for filesystem-only JSON inspection;
- `models --provider PROVIDER [--endpoint URL] [--executable PATH]
[--allow-host-discovery] [--json]` for bounded provider-model discovery;
- `run` for supervised provider command execution from positional, editor,
  or standard input, with named profile selection,
  `--reasoning-effort`, and optional `--json` output; and
- `model` for text-only unary or streaming local model requests, with explicit
  provider/model selection or `--profile NAME [--registry PATH]`, an optional `--output-schema` JSON Schema,
  `--reasoning-effort`, `--show-reasoning`, and optional `--json` output.

`run` requires exactly one command template or stored profile and explicit
`--allow-host-execution`. `model` exposes no tools and performs no host process
execution. Multiple case-sensitive profiles from different providers and
models MAY coexist in one configuration and are selected per `run` invocation.
`--file -` accepts explicit operator input on stdin; `--file PATH` is
rejected rather than embedding a file. Name artifacts in the prompt for a
tool-capable agent to read. A text-only model cannot resolve artifact paths.
`run --context PATH` includes only the named path as a prompt reference; it
does not pass the path as a provider attachment argument.

Typed external-agent profiles always use zero process retries; an explicit
positive `--max-retries` is rejected before spawning. Raw `--command` retains
its separately selected supervision policy (default three retries).
Native `model --profile` applies the stricter CLI timeout/output caps as well
as the pinned profile settings. Explicit profile-mode slot/first-token watchdog
overrides are unsupported and rejected rather than ignored.

## Required interfaces

The library requires caller-supplied working directory, context paths,
supervision policy, cancellation, profile storage location or I/O streams, and
provider configuration appropriate to the operation.

The native runtime requires embedding-host authority interfaces that
decide over canonical tool, arguments, resources, credentials, policy
revision, and budget. Another application may implement those traits without
depending on Kvist.

## Data and schemas

Shared registry TOML uses the typed schema defined in the shared registry
section. Raw command-template library helpers do not resolve backend identity
and are not a compatibility parser for registry files.
Provider-neutral model types represent messages, text, tool intent/results,
provider-supplied reasoning, provider/model and request identities, usage,
finish reason, capabilities, runtime events, and typed errors.

`ModelRequest.output_schema` is an optional component-owned JSON object using
Kvist's bounded common provider subset of JSON Schema 2020-12 keywords. The
subset excludes references, definitions, conditionals, `oneOf`, pattern
properties, and unknown keywords; schemas are limited to 256 KiB, 32 levels,
and 4,096 schema nodes. It is sent unchanged as Ollama `format` or
OpenAI-compatible `response_format.json_schema` with the stable envelope name
`kvist_output`. It is a provider-native generation constraint, not evidence
that returned text conforms to the schema.

Tool descriptors and intents use component-owned JSON Schema-compatible data
shapes where structured validation is required. A descriptor records stable ID
and version, input/output schema, effect class, required capability/resource
scope, timeout/output bounds, and retry/idempotency semantics. No external
schema file is currently the canonical library API.

`ModelRequest.max_output_tokens: Option<u32>` bounds generation when supplied.
Accepted values are `1..=1_048_576`; invalid values fail before network I/O.
llama-server receives `max_tokens`; Ollama receives `options.num_predict`.
An absent bound leaves existing provider defaults unchanged.

`DirectModelTransport::context_limit(model, cancellation)` discovers an
optional effective serving capacity, bounded to 1..=1048576 tokens, without
inference. llama-server first reads the selected model's runtime `meta.n_ctx`
from `/models`, ignoring entries explicitly not loaded. If that field is
absent or `/models` returns 404/405/501, it reads `default_generation_settings.n_ctx`
from model-qualified `/props`. It never uses llama-server `context_length` or
`n_ctx_train`. Ollama uses matching loaded-model `/api/ps` `context_length`
(an untagged name also matches its `:latest` form). Absent serving metadata
is `None`; malformed advertised serving metadata is an error. Discovery
retains numeric-loopback-only transport, bounded responses and one bounded
deadline. llama-server streaming requests include
`stream_options.include_usage`; providers may still omit usage, which
remains `None`. Canonical/wire requests fit 8 MiB, retaining all other bounds.

`ContextManager::refresh_serving` refreshes the same selected model. Missing
or temporarily unavailable capacity preserves the last provider-confirmed
limit for that session, ahead of any local hint. Persistent failures,
including malformed metadata, and cancellation still surface as errors.

`{prompt}`, `{prompt_json}`, `{context_files}`, `{target_directory}`, and
`{reasoning_effort}` are the documented command-template placeholders.
`{prompt_json}` emits one complete JSON string value. A requested reasoning
effort fails if the selected command does not declare
`{reasoning_effort}`. An absent effort removes a standalone
`{reasoning_effort}` argument and its immediately preceding option.

## Behavioral guarantees

Quotes group command arguments, but no shell syntax is interpreted. An empty
standalone context placeholder removes its immediately preceding option.
Prompt acquisition accepts exactly one explicit source, otherwise redirected
input, otherwise an optional editor at a terminal.

In plain-text mode, prompt execution forwards bounded provider output live and
does not append a completion message. When standard error is an interactive
terminal, the CLI identifies the initial prompt before provider output. JSON
mode captures bounded provider streams and emits exactly one object containing
the provider standard output as `content`. Captured bytes are decoded as UTF-8
with each invalid sequence replaced by U+FFFD.

Direct model streaming emits answer-text deltas and, when requested and
supplied by the provider, separate reasoning deltas. Plain text writes only
answer content to standard output; `--show-reasoning` writes provider-supplied
reasoning to standard error. `--json` emits one canonical terminal turn and is
mutually exclusive with `--show-reasoning`.
Plain text does not add line termination that was absent from provider answer
content.

The direct transport is the sole model transport. Structured-output schemas
and callable tools cannot be requested in the same turn; that combination
fails before provider I/O. Callers must parse and validate returned content
independently.

llama-server preserves explicit `finish_reason: "stop"` as `FinishReason::Stop`,
including when tool intents are present. Missing or null unary finish reasons,
or streams ending with `[DONE]` without an explicit non-null finish reason,
return `FinishReason::Other("unknown")`. Null or absent reasons on intermediate
stream deltas do not replace an explicit reason already received. These turns
remain untrusted; callers decide whether a finish reason permits final output
or tool dispatch. Non-string, oversized, or control-bearing finish reasons
return a typed malformed-response error.

Ollama's native `done: true` convention is distinct: stop, missing, or null
`done_reason` yields `ToolCalls` when native tool calls are present and `Stop`
otherwise. Both providers preserve explicit length, content-filter, and
provider-specific reasons without treating accompanying tools as success.

`DirectModelTransport::with_cadence_timeout` enables a streaming generation
progress watchdog. It starts after the first decoded nonempty answer/reasoning
fragment or native tool name/argument progress, and resets only on subsequent
such progress. llama-server tool name and JSON argument-string fragments count
as soon as their containing provider records decode; Ollama's decoded native
tool calls count before terminal intent delivery. Comments, heartbeats, empty
deltas, role/identity/control fields, usage-only records, HTTP chunk framing,
and undecoded record bytes do not reset cadence. Unary requests ignore cadence.

The slot watchdog bounds HTTP header acquisition; the first-body watchdog
bounds initial streaming body acquisition, not the first decoded token.
Receiving an incomplete initial record does not start cadence. Until meaningful
progress decodes, the caller's wall deadline and response/record byte bounds
still apply. Once cadence starts, an incomplete later record remains subject
to that cadence deadline. The earliest applicable deadline and cancellation
remain effective through response framing and event delivery.

A streaming transport call may carry an explicit per-call deadline that
overrides the transport's configured deadline, so a retrying caller can grant
an individual attempt more time without changing that configured bound. The
default streaming call uses the configured deadline; transports that cannot vary
the deadline keep their fixed bound via the default streaming path.

The supervisor retries only configured idle timeouts and deterministic repeated
output. Nonzero exit, spawn failure, stream failure, invalid input,
cancellation, wall timeout, output exhaustion, and write failure are terminal.
Before a retry it terminates and waits for the process group and supplies a
deterministic warning that earlier side effects may remain.

Profile updates preserve unrelated content, validate complete input and output,
and atomically create or replace the selected regular non-link file. Canonical
and retired configuration locations are never consulted by shared resolution.

Setup always tests the generated profile with the fixed prompt
`Reply with exactly: OK`. It neither asks for a test prompt nor asks for a
second host-execution confirmation. A failed test does not persist the profile
unless setup was invoked with `--force`; no interactive save-after-failure
prompt is offered. Qualification command output is captured within the
supervision bound rather than forwarded; setup reports only qualification
status.

For Ollama and llama-server, setup obtains model identifiers from `/api/tags`
and `/v1/models` respectively using numeric-loopback HTTP endpoints with
explicit ports. For Copilot and Gemini CLI, setup starts the selected
executable in ACP mode, initializes protocol version 1, and creates a no-prompt
session in the setup working directory with an empty MCP-server list and no
client-provided filesystem, terminal, or MCP bridges. The provider remains an
opaque host-authority process. Setup consumes `models.availableModels` from the
correlated `session/new` response.

The catalog preserves the first valid occurrence of each model ID in provider
order. Its current model is retained only when that exact ID is in the list;
otherwise the first model is the default selection. An empty or wholly invalid
catalog is a discovery failure. Setup appends `Other model ID...` after every
successful or fallback list and requests free-form input only after that entry
is selected. Discovery failure is visible and offers `auto` for Copilot or
Gemini, `default` for llama-server, or `llama3.1:8b` for Ollama before the
custom entry. Gemini's advertised or fallback `auto` is stored explicitly as
`--model auto`.

`models` exposes the same catalogs without running inference. Text output is
one validated model ID per line. JSON output is one object with
`format_version: 1`, `provider`, nullable `current_model_id`, and ordered
`models`; each model has `id`, `name`, and optional `description`. IDs are
1–256 printable ASCII bytes excluding braces. Names and descriptions are
bounded UTF-8 without control characters. JSON success is one object on stdout;
failures use stderr and nonzero status.

The provider input matrix is:

| Provider       | Discovery input                                                                | Default                  |
| -------------- | ------------------------------------------------------------------------------ | ------------------------ |
| `ollama`       | numeric-loopback HTTP endpoint, default `http://127.0.0.1:11434`               | first advertised model   |
| `llama-server` | numeric-loopback HTTP endpoint, default `http://127.0.0.1:9931`                | first advertised model   |
| `copilot`      | executable, default `copilot`; ACP host acknowledgement required outside setup | advertised current model |
| `gemini`       | executable, default `gemini`; ACP host acknowledgement required outside setup  | advertised current model |

`llama-cli` and custom wrappers return an explicit unsupported-catalog error
without spawning discovery. Their setup paths request an explicit file or
wrapper because neither exposes a provider model inventory.

Model transports return canonical output or explicit typed failure and never
authorize or execute tools. Unsupported capability fails rather than silently
degrading. External agents remain opaque whole processes.

## Errors and failure semantics

Blank, conflicting, oversized, non-UTF-8, non-regular, link-like, malformed,
unsupported, or unknown inputs fail before the relevant provider effect.
Provider and HTTP failures preserve bounded actionable context without
including raw payloads or secrets.

Cancellation, timeout, output overflow, loop detection, destination closure,
and descendants retaining output descriptors run explicit cleanup. A
descendant that escapes the process group is detected as terminal failure; the
component does not claim authority it cannot enforce.

## Security and authority

Host execution inherits the caller's filesystem, credential, executable, and
network authority. The standalone `run` CLI requires explicit acknowledgment
and the library names this mode directly. Standalone ACP model discovery
requires `--allow-host-discovery` for one no-prompt provider session. Setup
qualification treats the explicit setup action as acknowledgement for the
bounded provider-discovery commands and exact generated test command; this
convenience is not isolation and does not authorize any later `run`. ACP
discovery may initialize the selected CLI's configured provider session under
that inherited authority but does not send a prompt. Context paths do not
restrict access.

Endpoint probes are advisory and bounded. Local transports disable proxies and
redirects, allow only numeric loopback HTTP endpoints, bound request/response
data, and suppress payload-bearing third-party tracing from canonical output.

Tool calls are untrusted intent. Only a typed broker may validate and
canonicalize arguments, request a host decision, dispatch an allowed request
through the selected backend, validate/redact the result, and emit a bounded
runtime event.

## Compatibility and verification

The current public contract is pre-release and intentionally carries no
backward-compatibility commitment. Profile schema and provider-neutral types
remain explicitly versioned before a compatibility promise is made.

Conformance uses deterministic command, profile, setup, supervisor, direct
transport, stream, and cancellation tests. Real provider
promotion requires comparison with the direct adapter, dependency review,
security audit, and independent compliance review.
