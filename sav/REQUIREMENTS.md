<!-- kvist-requirements-version: 1 -->

# Sav Requirements

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Purpose and scope

`sav` provides a reusable, Linux-first Rust library and standalone CLI
for bounded operator-authored prompt acquisition, provider profile management,
shell-free command rendering, process supervision, local model transport, and the
provider-neutral native agent runtime.

Within Kvist, `sav` serves as the primary execution engine consumed by:

- **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI.
- **Bark (`kvist shell`)**: The deterministic CLI shell.
- **Sovra**: The decision engine subsystem handling paused tasks, choices, and
  deterministic scheduling.
- **Forma**: The proposal lifecycle subsystem handling architectural changes via
  `.kvist/proposals/`.
- **Blad**: The extended polyglot terminal viewer for markdown, code (syntect), diffs,
  and tool inspection, with no vertical scrollbar.

`sav` enforces bounded execution across the four core Kvist roles: `navigator`
(front-end guide), `developer`, `architect`, and `security-reviewer`.
Embedding hosts supply authority through narrow, typed interfaces.

## Stakeholders and concerns

Operators, task runners, and Krona tabs requiring responsive model transport.

## Architectural and Integration Requirements

### SAV-REQ-CONFIG-HIERARCHY

Configuration MUST resolve across the 5-file XDG configuration hierarchy:

1. System Providers: `/etc/kvist/providers.toml` (system-wide provider pool, decoupled from projects)
2. User Configuration: `$XDG_CONFIG_HOME/kvist/config.toml` (global user defaults)
3. User Providers: `$XDG_CONFIG_HOME/kvist/providers.toml` (falling back to `$XDG_CONFIG_HOME/sav/registry.toml`)
4. Project Configuration: `<project>/kvist.toml` (project-level settings)
5. Project Local Override: `<project>/.kvist/config.toml` (and `.kvist/providers.toml`)

Visual themes are shared centrally in `themes/`. Provider resolution precedence MUST be
deterministic, filesystem-only, and fail closed on invalid or malformed files:
`Explicit CLI flag > Project Local (.kvist/) > Project Root (kvist.toml) > User XDG > System (/etc/kvist/)`.
Whole named profile definitions replace lower-precedence definitions without field merging.

### SAV-REQ-RUNTIME-ROUTING

`sav` MUST execute scope-aware runtime state routing for all diagnostic journals,
execution sessions, and transcripts:

- **Project Bounds**: When executing within an identified project root, outputs MUST
  route to:
  - Logs: `<project>/.kvist/logs/`
  - Sessions: `<project>/.kvist/sessions/`
  - Transcripts: `<project>/.kvist/transcripts/`
- **Standalone Bounds**: When running outside an identified project root, outputs MUST
  route to XDG Base Directories:
  - Logs: `$XDG_STATE_HOME/kvist/logs/` (fallback: `$HOME/.local/state/kvist/logs/` or `sav/logs/`)
  - Sessions: `$XDG_DATA_HOME/kvist/sessions/` (fallback: `$HOME/.local/share/kvist/sessions/` or `sav/sessions/`)
  - Transcripts: `$XDG_DATA_HOME/kvist/transcripts/` (fallback: `$HOME/.local/share/kvist/transcripts/` or `sav/transcripts/`)

### SAV-REQ-SUBSYSTEM-INTEGRATION

- **Krona (`kvist`) Integration**: The runtime MUST supply streaming events,
  progress updates, model turns, and journal streams formatted for consumption by
  Krona's multi-tab conversational workspace TUI.
- **Bark (`kvist shell`) Integration**: The runtime MUST expose non-interactive,
  deterministic CLI commands and programmatic entry points for headless task
  execution, batch runs, and scripted pipelines.
- **Sovra Interfacing**: When an agent session yields on interactive choices, paused
  tasks, or human steering, `sav` MUST pause and yield execution to Sovra's
  deterministic scheduler without losing turn accounting or context.
- **Forma Lifecycle**: Model prompts, proposal evaluations, and diff reviews managed
  in `.kvist/proposals/` MUST execute through `sav`'s native runtime or supervised
  external backends.
- **Blad Presentation**: Markdown outputs, including supported Mermaid blocks,
  syntax-highlighted code blocks, unified diffs, and tool execution traces MUST
  be formatted for rendering in Blad without
  vertical scrollbars.

### SAV-REQ-ROLE-INTEGRATION

`sav` MUST support execution parameterized by the four core Kvist roles:

- `navigator`: Front-end guide and task exploration context.
- `developer`: Implementation, code editing, and test execution context.
- `architect`: System modeling, architectural review, and proposal drafting context.
- `security-reviewer`: Vulnerability analysis, compliance inspection, and security audit context.

The embedding host injects role-specific prompt templates, allowed tool brokers,
and budget ceilings. `sav` MUST enforce these boundaries and prevent unauthorized tool
execution or privilege expansion across role transitions.

### SAV-REQ-NATIVE-CARGO-CACHE

Rust wrappers MUST use native offline Cargo sources by default, retaining locked
protected and unlocked workspace variants. Only a deliberately staged fixed vendor
configuration MAY select an explicit export. Initialization MUST create private writable
Cargo administrative state at `${CARGO_HOME:-/tmp/cargo-home}` and sandbox-only links to
present read-only `/rust/cargo-registry` and `/rust/cargo-git` data mounts.
No host home, configuration, credentials, downloads, or source copies are permitted.
Tests MUST verify both wrapper variants, the absence of default source replacement,
and the integrity of private administrative data links.

### SAV-REQ-WORKSPACE-OFFLINE

The offline Rust subsystem MUST provide a workspace Rust wrapper with offline native
Cargo and Clippy resolution without forced `--locked` injection, alongside the existing
locked wrapper for protected execution. Selection, explicitly staged export
configuration, private homes, literal arguments, and network isolation MUST remain
strictly enforced.

### SAV-REQ-OFFLINE-SOURCE-CONFIG

Cargo and Clippy wrappers MUST consume an optional caller-staged fixed read-only
`/rust/runtime/vendor-config.toml` exclusively for explicit export sources. In the
absence of this file, wrappers MUST retain native offline cache resolution.
The embedding host validates and stages the file; `sav` only supplies the fixed wrapper.

## Functional requirements

### AR-REQ-PROVIDER-CONTEXT

Native transports MUST distinguish confirmed provider context overflow from other
request failures without exposing raw provider error text. The shared loop MUST
support fresh-context rollover without renewing task budgets or replaying completed
tool calls. Progress reporting MUST prefer reported usage and decode timings, label
estimates, and expose successful context compactions. Capacity discovery MUST report
the selected model's serving window, never a training limit. A fresh context for the
same model MUST retain the last confirmed serving window when refresh is temporarily
unavailable. Wire fixtures MUST distinguish runtime, training-only, and invalid
metadata. Native streaming MUST distinguish well-formed provider error records from
malformed wire data. Tests MUST verify that raw provider error text and unfinished tool
calls are never emitted.

### AR-REQ-RESILIENCE

Within documented bounded detection windows, native resilience MUST distinguish useful
progress from token production, successful no-op commands, and cosmetic argument
modifications. Rejected proposals, repeatable observations, recurring failures, and
bounded multi-action cycles MUST participate in detection. Legitimate rereads,
advancing pagination, changed-state verification, and long investigations MUST remain
usable. Recovery allowances MUST count opportunities to respond, not duplicate calls
within one batch, and MUST survive guidance and context compaction.

Streamed answer text and provider-supplied reasoning MUST be inspected independently
for exact and near-repeated passages across arbitrary chunk boundaries, including
100-, 150-, and 200-word periods. Detection MUST operate with bounded memory and work,
preserve UTF-8, and avoid treating distinct code, table, or list items as loops solely
because their structure repeats. Strong repetition MUST interrupt only the provider
operation, discard incomplete proposals, and invoke bounded autonomous correction
before reporting an honest stalled outcome. Length recovery MUST NOT enlarge repetitive
output. Cancellation, recording failure, explicit budgets, and tool authority remain
binding; recovery MUST NOT replay effects or silently alter sampling parameters.

Structured diagnostics MUST identify detection, recovery, failure category, effect
certainty, and stopping resource. Diagnostic recording MUST precede further effects.
Productive native runs retain uncapped defaults. Tests MUST cover malformed input,
unsuccessful recovery, false positives, batch fairness, state changes, compaction,
cancellation, and resource exhaustion.

### AR-REQ-LONG-SESSIONS

Native runs MUST have no default turn, wall-time, or cumulative-token cutoff. Hosts MAY
opt into positive per-task limits. Delivered operator guidance MUST renew the
unattended turn allowance and generation-attempt allowance without resetting explicitly
configured whole-task wall or token budgets or replaying effects. New tasks MUST start
fresh budgets. Cancellation, per-request bounds, context fitting, and repeated-action
protection MUST remain active. Progress reporting MUST expose the count of successful
context compactions across the entire conversation. Diagnostic journals MUST rotate at
64 MiB segments rather than terminating on total size; followers MUST traverse ordered
segments with bounded memory and no link-following.

### AR-REQ-SHARED-RUNTIME

The runtime MUST supply one bounded provider/profile registry and resolver for
standalone and embedding clients. Native model and external-agent backends MUST remain
distinct. Discovery, configured selection, qualification, and execution authorization
MUST remain separate; unknown capabilities MUST NOT be enabled. Explicit task
selections MUST NOT be replaced by loaded-model convenience. Persistence MUST be atomic,
private, bounded, and reject links and special files. Credentials MUST be references,
never inline secret material. Native registry selections and frontend overrides MUST
satisfy direct transport bounds before being advertised as usable.

Native conversation, context fitting, retry, tool-result sequencing, and control
mechanisms MUST remain independent of terminal and TUI types. Hosts inject tool/effect
authority and recording. Steering MUST be bounded and ordered, preserve explicit task
wall/token charges, renew unattended allowances on delivery, discard provisional
generations, pair skipped tool calls, and never replay effects. Cancellation and
shutdown remain distinct from steering.

Versioned live journals MUST record sequence and run identity, bound records and reads,
and expose explicit incomplete/terminal state. Required recording failure MUST stop
further effects. Read-only observers MUST NOT control or terminate execution. Optional
controls MUST require a private local capability, validate bounded messages, and
acknowledge actual delivery. External-agent execution MUST require an explicit
execution boundary and MUST NOT silently become an unconfined native transport.

### AR-REQ-MODEL-TIMINGS

Completed llama-server streaming and unary responses MUST retain available provider
evaluation durations, evaluated prompt tokens, generated tokens, and cached tokens
independently of total usage. Missing or invalid optional measurements MUST remain
unknown (`None`), not zero.

### AR-REQ-ACTIVE-MODEL

Read-only loaded-model discovery MUST recognize llama-server router metadata: `/props`
with `role = "router"` requires `/models` status inspection, selecting only an entry
with `status.value = "loaded"`. Standalone servers MAY advertise `model`, `model_alias`,
or `model_path`. Discovery MUST retain numeric-loopback authority, cancellation, a
shared probe deadline, 1-MiB response bounds, and a 128-model bound, without running
inference. Model identifiers MUST be nonblank, control-free, and at most 256 bytes.

### AR-REQ-PROMPT-COMMAND

The component MUST acquire one bounded prompt source, render documented command
placeholders without a shell, and build retries from fresh typed input with explicit
prior-attempt context. Named profiles MUST allow multiple providers, models, and
command configurations to coexist and be selectable per prompt. A requested reasoning
effort MUST be applied only through a declared template placeholder or a transport that
explicitly supports it; it MUST NOT be silently ignored or converted into shell text.

### AR-REQ-OUTPUT-PRESENTATION

Finite human model and replay output MUST use Blad. JSON is presented as
YAML, untyped prose as Markdown, and diagnostics as logs. Machine results and
byte-oriented process/stream interfaces MUST retain their native formats.

Plain-text prompt commands MUST write only provider answer content to standard output.
Interactive standard error streams MAY show initial prompt identification and live
progress, but MUST NOT append completion banners, statistics, or wrapper metadata.
JSON mode MUST suppress live streams and emit exactly one valid JSON object whose
`content` field contains the provider's standard output as text. Invalid UTF-8 byte
sequences MUST be replaced with U+FFFD.

Direct model mode MUST optionally expose bounded provider-supplied reasoning text or
summaries while streaming and in its canonical JSON result. Such data MUST be identified
as provider-supplied reasoning, remain separate from answer content, and MUST NOT be
described as hidden chain-of-thought. Providers that do not emit reasoning remain valid.

### AR-REQ-SUPERVISION

Supervision MUST stream bounded output, detect configured idle and loop conditions,
enforce cancellation and wall/output limits, terminate and reap the Linux process group
before return or retry, and treat unknown side effects as potentially retained.

### AR-REQ-OFFLINE-RUST-RUNTIME

The library MUST provide fixed offline Rust runtime scripts reusable by Krona and
Bark without owning mount authority or discovering host installations. The scripts
MUST initialize private sandbox selection settings from read-only templates, preserve
installed-only selection, and align Cargo/compiler/doc selection. Protected Cargo
wrappers MUST retain offline and locked flags; workspace wrappers MUST remain offline
without forced locking. Native cache resolution is the default; only explicitly staged
portable-export configuration MAY select directory-source replacement.
When an embedding host supplies a private component build-view directory, Cargo MUST
use that directory and compiler/formatter source arguments MUST map back to the
component namespace.

### AR-REQ-PROFILES

Named provider profiles MUST use strict bounded TOML, preserve unrelated formatting and
values, validate before and after mutation, resolve safe configuration locations, and
persist through synchronized atomic replacement.

### AR-REQ-SETUP

Setup MUST use caller-provided terminal-neutral I/O, maintained provider templates,
bounded advisory probes, and explicit executable/model selection. Before accepting a
provider model identifier, setup MUST obtain the provider's bounded model catalog when
a machine-readable catalog is available, present numbered choices, and place manual
entry behind an explicit custom-model choice. Ollama and llama-server MUST use their
HTTP model-list interfaces; Copilot and Gemini CLI MUST use their account-aware ACP
session model lists. Discovery failure MUST be visible and MAY fall back to documented
provider defaults plus the custom choice.

The standalone runtime MUST provide a non-interactive command (`sav models`) that lists
discovered provider models in deterministic text or JSON form. Discovery MUST be
bounded by time, output bytes, model count, and model-identifier size, must not invoke
inference, and must clean up every helper process. ACP-backed standalone discovery MUST
require an explicit `--allow-host-discovery` acknowledgement.

Setup MUST qualify the generated command automatically with one fixed minimal test
prompt (`Reply with exactly: OK`) rather than asking the user for a test prompt. Failed
qualification MUST prevent persistence unless `--force` is supplied. Qualification
output MUST remain bounded and MUST NOT be forwarded as setup presentation.

### AR-REQ-MODEL-TRANSPORT

Shared native profiles MUST default to a two-hour request deadline and accept positive
deadlines up to 24 hours. Host task deadlines MUST clip each request, explicit profile
deadlines MUST remain authoritative, and cadence/retry/response limits MUST remain
independent. Invalid deadlines MUST fail before network I/O.

Capacity metadata and unary generation MUST use their caller's complete request deadline
for response headers, not the streaming header watchdog. A header timeout MUST describe
missing HTTP headers, not assert exhausted model slots. Streaming header and first-body
stages MUST remain separately bounded, and cancellation MUST retain precedence.
Premature EOF within HTTP headers, a declared body, or chunk framing MUST be a
retryable transport error.

Direct local Ollama and llama-server transports MUST support bounded unary and streamed
text and structured tool-intent translation without executing tools. Endpoints,
requests, responses, deadlines, cancellation, identities, usage, finish reasons, and
errors MUST remain explicit.

llama-server finish reasons MUST NOT be inferred from tool-call presence or the
streaming terminal marker. Explicit `stop` MUST remain `Stop` even when tool intents
accompany it; missing or null terminal reasons MUST remain unknown. Malformed non-null
finish reasons MUST fail explicitly. Native Ollama terminal tool calls MAY normalize a
normal stop or absent reason to `ToolCalls`, but explicit length, content-filter, and
unknown reasons MUST remain distinct.

An enabled streaming cadence watchdog MUST start only after meaningful decoded
generation progress and MUST reset only on nonempty text, provider reasoning, or native
tool progress. HTTP framing, SSE comments, empty deltas, control fields, and usage
records MUST NOT extend that watchdog.

An optional `ModelRequest.max_output_tokens` MUST be positive and bounded (1..=1048576)
when present, MUST be honored as llama-server `max_tokens` and Ollama
`options.num_predict`, and MUST NOT execute tools.

The direct transport MUST accept a bounded host-owned common JSON Schema 2020-12
provider subset for provider-native structured output, MUST reject incompatible
schema-and-tool requests before provider I/O, and MUST NOT represent provider
enforcement as output validation.

### AR-REQ-NATIVE-RUNTIME

The native runtime MUST separate model transport, bounded agent loop, typed tool
broker, host authorization, execution backend, and redacted runtime events. Tool intent
is untrusted and MUST NOT cause effects without an explicit host decision and selected
backend.

### AR-REQ-ACP-SESSION

The component MUST provide a bounded ACP v1 session backend that drives turns against
an external agent in the embedding host's selected effect scope. `sav` MUST NOT select
or substitute a scope, provider, or model. If the peer reports an active model
conflicting with the host's explicit selection, `sav` MUST fail immediately.

It MUST negotiate `initialize` v1, open a session in the designated working directory
with an empty MCP-server list and no client filesystem, terminal, or MCP capabilities,
send prompt turns, and map agent output, reasoning, reported usage, plans, tool updates,
and stop reasons into the common journal event stream. It MUST use bounded
newline-delimited JSON framing, correlate numeric response IDs, and deny
provider-to-client reverse requests without granting effects or ending a valid prompt.
Frame sizes, queue lengths, and total throughput MUST be bounded; protocol output and
stderr MUST remain separate streams. It MUST advertise no host filesystem or terminal
callbacks and MUST deny unsupported reverse requests. ACP output MUST be bounded and
untrusted, mapped into the journal but never treated as native tool intent or effect
authority. Cancellation and mandatory recording failure MUST tear down the session
through host-owned process-group cleanup.

### AR-REQ-ADAPTER-BOUNDARY

Third-party provider libraries MAY implement private adapters but MUST NOT replace
canonical component types, host policy, authorization, tool execution, evidence, or
public serialized state.

## Quality requirements and constraints

- **Platform Target**: Linux is the sole supported executable target.
- **Language Standards**: Rust 1.95 (MSRV) and edition 2024. Safe Rust is strictly
  preferred. Unsafe code is restricted to minimal, documented signal-handling blocks.
- **Memory and Size Bounds**:
  - Prompts: Nonblank UTF-8, at most 1 MiB.
  - Profiles: UTF-8 TOML, at most 64 KiB, at most 128 unique profiles per registry.
  - Commands: Rendered argv at most 256 entries and 2 MiB.
  - HTTP Payloads: Wire requests at most 8 MiB, response headers/bodies bounded.
  - Diagnostic Journals: Record lines at most 64 KiB; segment rotation at 64 MiB.
  - Control Messages: Socket frames at most 20 KiB; text payloads at most 16 KiB.
    Local control endpoints must use an owner-private runtime directory outside
    the working tree, including when `TMPDIR` points into that tree.
  - ACP Sessions: Frame lines at most 64 KiB; max 4096 frames / 4 MiB total traffic.
- **Shell-Free Execution**: Commands are spawned directly with literal argument vectors.
  No shell expansion, operators, or pipelines are interpreted.
- **Network Isolation**: Local HTTP transports allow only numeric loopback endpoints
  (`127.0.0.1`, `::1`) with explicit ports. Proxies, redirects, TLS, and DNS names are
  rejected.

## Acceptance and traceability

- Model transport and streaming assertions verify AR-REQ-MODEL-TRANSPORT.
- XDG provider resolution and concurrency limits verify SAV-REQ-CONFIG-HIERARCHY and SAV-REQ-SUBSYSTEM-INTEGRATION.
