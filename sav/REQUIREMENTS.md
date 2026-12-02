<!-- kvist-requirements-version: 1 -->

# Sav Requirements

## SAV-REQ-NATIVE-CARGO-CACHE

Under ADR 0020, Rust wrappers MUST use native offline Cargo sources by default, retaining
locked protected and unlocked workspace variants. Only a deliberately staged
fixed vendor configuration MAY select an explicit export. Initialization MUST
create private writable Cargo administrative state and sandbox-only links to
present read-only `/rust/cargo-registry` and `/rust/cargo-git` data mounts.
No host home/configuration/credentials, downloads or source copies are added.
Tests MUST cover both variants, absence of default replacement and private
administration/data links. Hosts retain resource and network authority.
This scoped human-requested intent/task bundle has an explicit local advisory
exception; no receipt, acceptance or implementer certification is recorded.

## SAV-REQ-WORKSPACE-OFFLINE

Provide a workspace Rust wrapper with offline but not forced-locked Cargo/
Clippy resolution. Retain the existing locked wrapper for protected consumers.
Selection, explicitly staged export configuration, private homes, literal arguments and
network authority MUST remain unchanged. Test actual wrapper arguments and
consumer native offline lock resolution. This user-directed ADR 0019 bundle
has an explicit local advisory exception while receipts are unavailable.

## SAV-REQ-OFFLINE-SOURCE-CONFIG

Cargo and Clippy wrappers MUST consume an optional caller-staged fixed
read-only `/rust/runtime/vendor-config.toml` only for explicit export sources.
Absence MUST retain native cache resolution. This permits
explicit portable exports containing locked Git/alternate sources without accepting model
paths or adding execution/network authority. The caller validates the file;
Sav only supplies the fixed wrapper. This requested consolidation has an
explicit advisory exception while receipt enforcement is unavailable.

## Shared registry configuration acceptance (ADR 0015)

- One bounded typed representation MUST distinguish native local HTTP models
  from external agents and expose pinned, source-bound named resolution.
- Explicit/project/user precedence MUST be deterministic, filesystem-only and
  fail closed for invalid input. Dynamic catalog IDs MUST remain advisory.
- Shared setup MUST reuse catalog discovery and qualification, preserve atomic
  writes, disclose inherited authority/billing, and store no inline secrets.
- Tests MUST cover malformed/unknown fields, precedence, pinning, disabled
  profiles, capability separation, endpoint constraints, and atomic persistence.

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Purpose and scope

`sav` provides a reusable Linux-first Rust library and standalone CLI
for bounded operator-authored prompt acquisition, provider profile management, shell-free command
rendering, process supervision, local model transport, and the
provider-neutral native agent runtime.

It is independent of Kvist component discovery, task queues, roles, project
policy, artifact promotion, and compliance evidence. An embedding host supplies
authority through narrow interfaces.

## Stakeholders and concerns

- Embedding hosts need stable provider-neutral mechanisms without reverse
  dependencies.
- CLI users need explicit host-authority warnings and actionable failures.
- Provider integrations need faithful request, streaming, usage, identity,
  deadline, and cancellation translation.
- Security reviewers need bounded untrusted input, private adapters, no shell,
  safe endpoint policy, and complete process cleanup.
- Runtime implementers need explicit ownership of loop, broker, backend, and
  event responsibilities.

## Functional requirements

### AR-REQ-PROVIDER-CONTEXT

Native transports MUST distinguish confirmed provider context overflow from
other request failures without exposing raw provider error text. The shared
loop MUST support fresh-context handoff without renewing task budgets or
replaying tool calls. Progress MUST prefer reported usage and decode timings,
label estimates, and expose successful context reductions and handoffs.
Capacity discovery MUST report the selected model's serving window, never a
llama-server training limit. A fresh context for the same model MUST retain
the last confirmed serving window when refresh is temporarily unavailable.
Wire fixtures MUST distinguish runtime, training-only, and invalid metadata.
Native streaming MUST distinguish well-formed provider error records, including
the known llama-server grammar-stack failure, from malformed wire data. Tests
MUST cover both cases and verify that provider error text and unfinished tool
calls are not returned.

### AR-REQ-RESILIENCE

Within its documented bounded detection windows, native resilience MUST
distinguish useful progress from token production,
successful no-op commands and cosmetic argument changes. Rejected proposals,
repeatable observations, recurring failures and bounded multi-action cycles
MUST participate in detection. Legitimate rereads, advancing pagination,
changed-state verification and long investigations MUST remain usable.
Recovery allowances MUST count opportunities to respond, not duplicate calls
within one batch, and MUST survive guidance and lossy context compaction.

Streamed answer and provider-supplied reasoning MUST be inspected independently
for exact and near-repeated passages across arbitrary chunk boundaries,
including 100-, 150- and 200-word periods. Detection MUST have bounded retained
state and work, preserve UTF-8, and avoid treating distinct code/table/list
items or quotations as loops solely because their structure repeats.
Strong repetition MUST interrupt only the provider operation, discard
incomplete proposals and receive bounded autonomous correction before an
honest stalled outcome. Length recovery MUST NOT enlarge repetitive output.
Cancellation, recording failure, explicit budgets and tool authority remain
binding; recovery MUST NOT replay effects or change model sampling silently.

Structured diagnostics MUST identify detection, recovery, failure category,
effect certainty and stopping resource. Required diagnostic recording MUST
precede further effects. Productive native runs retain uncapped defaults.
These deterministic heuristics do not certify semantic task progress or detect
every loop. Tests MUST cover malformed input, unsuccessful recovery, false positives,
batch fairness, state changes, compaction, cancellation and resource exhaustion.
This human-directed change receives ordinary advisory intent review; no
implemented Kvist receipt or component acceptance is claimed.

The following stable identifiers define the reusable runtime's mandatory
behavior. Host-specific policy may impose stricter execution constraints.

### AR-REQ-LONG-SESSIONS

Native runs MUST have no default turn, wall-time or cumulative-token cutoff.
Hosts MAY opt into positive per-task limits. Delivered human guidance MUST
renew the unattended turn allowance and generation-attempt allowance, without
resetting explicitly selected whole-task wall/token budgets or replaying effects.
New tasks MUST start fresh budgets. Cancellation, per-request bounds, context
fitting and repeated-action protection MUST remain effective without run caps.
Progress MUST expose the count of successful context compactions across the
conversation, including across tasks, without counting failed/no-op preflights.
Diagnostic journals MUST rotate at 64 MiB rather than fail on total size;
followers MUST traverse ordered segments with bounded memory and no link
following. Tests MUST cross the former 500-turn and 64-MiB cutoffs.
This human-requested change has an explicit advisory exception while review
receipts are unavailable; independent observations are not acceptance.

### Shared native runtime verification (ADR 0015)

The native runtime control boundary MUST expose finite message/byte bounds and
correlated identities. Regression evidence MUST include quiet-provider
interruption, backoff wakeup, effect completion before guidance, complete
skipped-result pairing, final-answer/submission arbitration, pre-claim
edit/withdraw, required-delivery recording failure, shutdown, and preservation
of explicit wall/token budgets and finite retries without human intervention.
Delivered guidance renews the generation allowance. Hosts using low-level mechanisms retain
authorization, delivery recording and policy responsibilities.

### AR-REQ-SHARED-RUNTIME

The reusable runtime MUST supply one bounded provider/profile registry and
resolver for standalone and embedding clients. Native model and external-agent
backends MUST be distinct. Discovery, configured selection, qualification and
run authorization MUST remain distinct; unknown capabilities MUST NOT be
enabled. Explicit task selections MUST not be replaced by loaded-model
convenience. Persistence MUST be atomic, private, bounded and reject links and
special files. Credentials MUST be references, never inline secret material.
Native registry selections and frontend overrides MUST satisfy the direct
transport's model-selector bounds before they are advertised as usable.

Native conversation, context fitting, retry, tool-result sequencing and control
mechanisms MUST remain independent of terminal and maerg types. Hosts inject
tool/effect authority and recording. Steering MUST be bounded and ordered,
preserve explicit task wall/token charges, renew unattended allowances on
delivery, discard provisional generations,
pair skipped tool calls, and never replay effects. Cancellation and shutdown
remain distinct from steering.

Versioned live journals MUST record sequence and run identity, bound records
and reads, and expose explicit incomplete/terminal state. Required recording
failure MUST stop further effects. Read-only observers MUST not control or
terminate execution. Optional controls MUST require a private local capability,
validate bounded messages, and acknowledge actual acceptance/delivery.
External-agent execution MUST require an explicit execution boundary and MUST
NOT silently become an unconfined native transport.

### AR-REQ-MODEL-TIMINGS

Completed llama-server streaming and unary responses MUST retain available
provider evaluation durations, evaluated prompt tokens, generated tokens and
cached tokens independently of total usage. Missing or invalid optional
measurements MUST remain unknown, not zero. No extra inference or provider
lifecycle authority is required.

### AR-REQ-ACTIVE-MODEL

Read-only loaded-model discovery MUST recognize llama-server router metadata:
`/props` with `role = "router"` requires `/models` status inspection, selecting
only an entry with `status.value = "loaded"`. Standalone servers MAY advertise
`model`, `model_alias`, or `model_path`. Discovery MUST retain numeric-loopback
authority, cancellation, a shared probe deadline, 1-MiB response bounds, and a
128-model bound, without inference or model loading. Model identifiers MUST be
nonblank, control-free and at most 256 bytes. A deliberate advisory exception
covers this human-requested repair while receipts remain unimplemented.

### AR-REQ-PROMPT-COMMAND

The component MUST acquire one bounded prompt source, render documented command
placeholders without a shell, and build every retry from fresh typed input with
explicit prior-attempt context. Named profiles MUST allow multiple providers,
models, and command configurations to coexist and MUST be selectable per
prompt. A requested reasoning effort MUST be applied only through a declared
template placeholder or a transport that explicitly supports it; it MUST NOT be
silently ignored or converted into shell text.

### AR-REQ-OUTPUT-PRESENTATION

Plain-text prompt commands MUST write only provider answer content to standard
output. They MAY show the initial prompt and live provider progress on an
interactive standard error stream, but MUST NOT append success banners,
statistics, or wrapper metadata. JSON mode MUST suppress live provider streams
and emit exactly one valid JSON object whose `content` field contains the
provider's standard output as text. Invalid UTF-8 byte sequences MUST be
replaced with U+FFFD rather than making the JSON invalid or exposing a partial
object.

Direct model mode MUST optionally expose bounded provider-supplied reasoning
text or summaries while streaming and in its canonical JSON result. Such data
MUST be identified as provider-supplied reasoning, MUST remain separate from
answer content, and MUST NOT be described as hidden chain-of-thought. Providers
that do not emit reasoning remain fully valid.

### AR-REQ-SUPERVISION

Supervision MUST stream bounded output, detect configured idle and loop
conditions, enforce cancellation and wall/output limits, terminate and reap
the Linux process group before return or retry, and treat unknown side effects
as potentially retained.

### AR-REQ-OFFLINE-RUST-RUNTIME

The library MUST provide fixed offline Rust runtime scripts reusable by Skott
and maerg without owning mount authority or discovering host installations.
The scripts MUST initialize private sandbox selection settings from read-only
templates, preserve installed-only selection and align Cargo/compiler/doc and
companion selection. Protected Cargo wrappers MUST retain offline/locked flags;
workspace wrappers MUST remain offline without forced locking. Native cache
resolution is the default; only explicitly staged portable-export configuration
may select directory-source replacement.
Callers MUST validate and mount the resources; scripts confer no isolation.
When the embedding host supplies a private component build-view directory,
Cargo MUST use that directory and compiler/formatter source arguments MUST
map back to the existing writable component namespace, without writable peers.
The requested repair has an explicit advisory exception while receipts are
unimplemented. Tests precede implementation; independent review remains required.

### AR-REQ-PROFILES

Named provider profiles MUST use strict bounded TOML, preserve unrelated
formatting and values, validate before and after mutation, resolve safe
configuration locations, and persist through synchronized atomic replacement.

### AR-REQ-SETUP

Setup MUST use caller-provided terminal-neutral I/O, maintained provider
templates, bounded advisory probes, and explicit executable/model selection.
Before accepting a provider model identifier, setup MUST obtain the provider's
bounded model catalog when a machine-readable catalog is available, present
numbered choices, and place manual entry behind a final explicit custom-model
choice. Ollama and llama-server MUST use their HTTP model-list interfaces;
Copilot and Gemini CLI MUST use their account-aware ACP session model lists.
Discovery failure MUST be visible and MAY fall back only to a documented
provider default plus the explicit custom-model choice. File-backed and custom
wrapper providers, which expose no model catalog, MUST identify their path or
wrapper selection as manual.

The standalone runtime MUST provide a non-interactive command that lists the
same discovered provider models in deterministic text or JSON form. Discovery
MUST be bounded by time, output bytes, model count, and model-identifier size,
must not invoke a model prompt, and must clean up every helper process.
ACP-backed standalone discovery MUST require an explicit
`--allow-host-discovery` acknowledgement for that one provider session.

It MUST qualify the generated command automatically with one fixed, minimal,
nonblank test prompt rather than asking the user to supply a prompt or repeat a
host-authority acknowledgement. The setup action itself is the acknowledgement
for the bounded provider discovery and exact qualification commands. Failed
qualification MUST prevent persistence without offering an interactive bypass;
an explicit `--force` MAY persist the failed profile with a warning.
Qualification and discovery use current host authority and do not claim tool
or filesystem isolation. Qualification output MUST remain bounded and MUST NOT
be forwarded as setup presentation.

### AR-REQ-MODEL-TRANSPORT

Shared native profiles MUST default to a two-hour request deadline and accept
positive deadlines through 24 hours, matching the direct transport ceiling.
Host task deadlines MUST still clip each request, explicit shorter profile
deadlines MUST remain authoritative, and cadence/retry/response limits MUST
remain independent. Invalid deadlines MUST fail before network I/O.
This requested slow-local-model repair has a deliberate advisory exception
while review receipts remain unavailable.

Capacity metadata and unary generation MUST use their caller's complete
request deadline for response headers, not the streaming 15-second header
watchdog. A header timeout MUST describe the observed missing HTTP headers,
not assert exhausted model slots. Streaming header and first-body stages MUST
remain separately bounded and cancellation MUST retain precedence.
Premature EOF within HTTP headers, a declared body or chunk framing MUST be a
retryable transport error, not a complete turn or a malformed-payload fallback.
This human-requested repair has an explicit advisory exception while receipts
are unavailable.

The direct transport MUST expose bounded selected-model serving-context
discovery without inference or tool execution, preserve local-only endpoint
policy, distinguish unavailable capacity from a numeric limit, and reject
malformed/nonpositive/out-of-bound metadata. llama-server requests MUST request
streaming usage. Unknown usage MUST remain unknown. Capacity discovery and
larger-context requests MUST retain explicit response/request byte ceilings.

The October remediation has an explicit human-requested advisory-review
exception because acceptance receipts are not implemented; separate post-code
security and compliance review remain required.

Direct local Ollama and llama-server transports MUST support bounded unary and
streamed text and structured tool-intent translation without executing tools.
Endpoints, requests, responses, deadlines, cancellation, identities, usage,
finish reason, and errors MUST remain explicit.

llama-server finish reasons MUST NOT be inferred from tool-call presence or
the streaming terminal marker. An explicit `stop` MUST remain `Stop` even
when tool intents accompany it; a missing or null terminal reason MUST remain
unknown rather than being promoted to successful text or tool completion.
Malformed non-null finish reasons MUST fail explicitly. Native Ollama terminal
tool calls MAY normalize a normal stop or absent reason to `ToolCalls`, but
explicit length, content-filter, and unknown reasons MUST remain distinct.

An enabled streaming cadence watchdog MUST start only after meaningful decoded
generation progress and MUST reset only on nonempty text, provider-supplied
reasoning, or native tool name/argument progress. HTTP framing, SSE comments,
empty deltas, control fields, and usage records MUST NOT extend that watchdog.
Tool fragments MUST count before complete tool intents are emitted. Header/slot
allocation and first-body watchdogs MUST remain separate I/O stages; caller
deadlines and cancellation MUST continue to bound every stage.

An optional `ModelRequest.max_output_tokens` MUST be positive and bounded when
present, MUST be honored as llama-server `max_tokens` and Ollama
`options.num_predict`, and MUST not execute tools. Missing output bounds retain
provider defaults. Qualifying fixtures MUST cover both protocols and reject
invalid bounds before provider I/O.

The direct transport MUST accept a bounded host-owned common JSON Schema
2020-12 provider subset for provider-native structured output, MUST reject
incompatible schema-and-tool requests before provider I/O rather than silently
dropping either constraint, and MUST NOT represent provider enforcement as
output validation.

### AR-REQ-NATIVE-RUNTIME

The planned native runtime MUST separate model transport, bounded agent loop,
typed tool broker, host authorization, execution backend, and redacted runtime
events. Tool intent is untrusted and cannot cause effects without an explicit
host decision and selected backend.

### AR-REQ-ACP-SESSION

The component MUST provide a bounded ACP v1 session backend that drives turns
against an external agent (Copilot first) in the embedding host's selected
effect scope. Sav MUST NOT select or substitute a scope, provider, or model.
If the peer reports an active model conflicting with the host's explicit
selection, Sav MUST fail rather than continue the session.
It MUST negotiate `initialize` v1, open a session in that scope's cwd with an
empty MCP-server list and no client
filesystem, terminal, or MCP capabilities, send prompt turns, and map agent
output, reasoning, reported usage, plans, tool updates and stop reasons into the common journal event
stream. It MUST use bounded newline-delimited JSON framing, correlate
numeric response IDs, and deny provider-to-client requests without granting
effects or unnecessarily ending a valid prompt. Frame sizes,
queue lengths, and total throughput MUST
be bounded; protocol output and stderr MUST remain separate streams. It MUST
advertise no host filesystem or terminal callbacks and MUST deny unsupported
reverse requests. It MUST NOT own a workspace grant, an inference channel, or
host credentials; the embedding host supplies the run-scoped inference-only
channel and the cancellation capability. ACP output MUST be bounded and
untrusted, mapped into the journal but never treated as native tool intent or
as authority for an effect. Cancellation and mandatory recording failure MUST
both tear the session down through host-owned process-group cleanup. Sav
MUST surface unsupported capabilities rather than assuming them. Tests MUST
use a deterministic fake agent over bounded stdio and MUST NOT require a
real Copilot CLI, model, or network.

The standalone session driver MUST be usable with host-supplied streams,
an observation sink and a lifecycle callback, without spawning a process.
The host MUST pin and qualify the executable/protocol pair before using this driver
in a live sandbox; an in-memory wire fixture is not provider qualification.

### AR-REQ-ADAPTER-BOUNDARY

Third-party provider libraries MAY implement private adapters but MUST NOT
replace canonical component types, host policy, authorization, tool execution,
evidence, or public serialized state.

## Quality requirements and constraints

- Rust 1.95 (MSRV) and edition 2024 are supported. Safe Rust is preferred;
  unsafe MAY be used only when necessary and minimally scoped, with documented
  justification and safety invariants, targeted verification, and independent
  review. This is not a promise of an unsafe-free implementation.
- Linux is the only executable target.
- Prompt input is nonblank UTF-8 at most 1 MiB.
- Profile configuration is UTF-8 TOML at most 64 KiB with at most 128 unique
  profiles; names and commands have explicit bounds.
- Idle timeout, retries, wall time, output, retained loop text, HTTP request,
  and response sizes have explicit hard maxima.
- Commands are spawned directly. Shell expansion, pipelines, redirection, and
  operators have no special meaning.
- Host execution is never described as isolated. Context paths are command
  arguments, not an access-control boundary.
- Local HTTP adapters reject proxies, redirects, TLS, non-loopback or
  non-numeric endpoints, oversized payloads, and unbounded responses.
- Setup and standalone HTTP model discovery use the same numeric-loopback,
  explicit-port endpoint restriction as local model transports.
- Capabilities are tracked separately as advertised, conformance-tested, and
  policy-enabled.
- Provider-native structured-output schemas are bounded untrusted input;
  returned content is independently validated by the embedding host.

## Acceptance and traceability

Each requirement requires deterministic unit or integration tests with fake
providers or local loopback servers. Process-group, signal, timeout, output,
configuration, filesystem, and endpoint guarantees require Linux-native tests.
Provider promotion requires targeted security audit and independent compliance
review.

Capacity fixtures MUST distinguish llama-server router discovery, its standalone
404 fallback, and Ollama's loaded-model route. Fixture repairs MUST preserve
selected-model matching, malformed-capacity rejection and deadline assertions.
This human-requested test repair has an explicit advisory exception while
review receipts are unavailable; it does not change transport authority.

The consumer boundary is defined in [`CONTRACT.md`](CONTRACT.md), private
realization in [`DESIGN.md`](DESIGN.md), supplemental authority design in
[`../../docs/architecture.md`](../../docs/architecture.md),
and Rig evaluation evidence in ADR 0009.
