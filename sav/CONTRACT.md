<!-- kvist-contract-version: 1 -->

# Sav Contract

The key words MUST, MUST NOT, REQUIRED, SHALL, SHALL NOT, SHOULD, SHOULD NOT,
RECOMMENDED, MAY, and OPTIONAL in this document are to be interpreted as
described in BCP 14 (RFC 2119 and RFC 8174) when, and only when, they appear in
all capitals.

## Boundary and Ownership

- **Component ID:** `sav`
- **Contract IDs:** `sav.library/v1`, `sav.cli/v1`
- **Owner:** standalone `sav` crate
- **Consumers:**
  - **Krona (`kvist`)**: Primary multi-tab conversational workspace TUI.
  - **Bark (`kvist shell`)**: Deterministic CLI shell.
  - **Sovra**: Decision engine subsystem handling paused tasks, choices, and deterministic scheduling.
  - **Forma**: Proposal lifecycle subsystem handling architectural changes via `.kvist/proposals/`.
  - **Blad**: Extended polyglot terminal viewer for markdown, code (syntect), diffs, and tool inspection, with no vertical scrollbar.
  - Standalone `sav` CLI users.

`sav` owns reusable prompt acquisition, shell-free command rendering, provider profile
resolution, process supervision, local model transport, capability tracking, loop
resilience, tool broker interfaces, execution-backend interfaces, and diagnostic runtime
event mechanisms. It enforces task boundaries across the four core Kvist roles:
`navigator` (front-end guide), `developer`, `architect`, and `security-reviewer`.
Embedding hosts supply tool execution authority, credentials, and compliance evidence.

## Configuration Hierarchy and Runtime State Routing

### 5-File Configuration Hierarchy

Configuration is resolved across five deterministic tiers:

1. **System Providers**: `/etc/kvist/providers.toml` (decoupled, shared provider definitions)
2. **User Configuration**: `$XDG_CONFIG_HOME/kvist/config.toml` (global user defaults)
3. **User Providers**: `$XDG_CONFIG_HOME/kvist/providers.toml` (or `$XDG_CONFIG_HOME/sav/registry.toml`)
4. **Project Configuration**: `<project>/kvist.toml` (version-controlled project baseline)
5. **Project Local Override**: `<project>/.kvist/config.toml` (and `.kvist/providers.toml`)

Visual themes are shared centrally in `themes/`. Provider resolution precedence is:
`Explicit CLI flag > Project Local (.kvist/) > Project Root (kvist.toml) > User XDG > System (/etc/kvist/)`.
Resolution is filesystem-only, never probes network endpoints or executables during
lookup, and fails closed on malformed files. Complete named definitions replace
lower-precedence definitions without field merging.

### Scope-Aware Runtime State Routing

All diagnostic journals, execution sessions, and transcripts route based on project bounds:

- **Project Scope**: When operating within an identified project root:
  - Logs: `<project>/.kvist/logs/`
  - Sessions: `<project>/.kvist/sessions/`
  - Transcripts: `<project>/.kvist/transcripts/`
- **Standalone Scope**: When executing outside a project root:
  - Logs: `$XDG_STATE_HOME/kvist/logs/` (fallback: `$HOME/.local/state/kvist/logs/` or `sav/logs/`)
  - Sessions: `$XDG_DATA_HOME/kvist/sessions/` (fallback: `$HOME/.local/share/kvist/sessions/` or `sav/sessions/`)
  - Transcripts: `$XDG_DATA_HOME/kvist/transcripts/` (fallback: `$HOME/.local/share/kvist/transcripts/` or `sav/transcripts/`)

## Offline Rust Toolchain Contracts

### Native Cargo Cache Resolution

`offline_rust::{wrapper, workspace_wrapper}` forces offline native Cargo resolution
without default `source.*` overrides.

- `offline_rust::wrapper`: Retains `--locked` for protected execution contexts.
- `offline_rust::workspace_wrapper`: Provides native offline resolution without injected `--locked`.
  Caller arguments remain literal and may explicitly request locked resolution.

Both wrappers call host-provided launchers: workspace wrappers invoke `/rust/rustup`
while protected wrappers use `/usr/bin/rustup`. Neither wrapper grants network access
or host write access.

Initialization via `INITIALIZE` configures private rustup settings and private Cargo
administrative state at `${CARGO_HOME:-/tmp/cargo-home}`, linking present
`/rust/cargo-registry` and `/rust/cargo-git` data mounts at `registry` and `git`.
Host credentials and configurations are not read or copied.

### Fixed Offline Source Configuration

Cargo and Clippy wrappers conditionally apply `/rust/runtime/vendor-config.toml`
exclusively when the host deliberately stages portable-export configuration.
Absence of this file preserves native offline cache resolution.

## Shared Native Runtime API

### Operational Diagnostics and Stopping Causes

- `BudgetResource`: Stable snake-case enum: `WallTime`, `ModelTokens`, `Turns`,
  `ModelAttempts`, `Context`.
- `StopReason`: Adjacent-tagged `{kind, resource}` enum: `Completed`, `NoWork`,
  `Cancelled`, `Limit(resource)`, `Stalled`, `Failed`, `GuidanceRequired`, `ModelFailed`.
  `ModelFailed` identifies a terminal model transport failure independently of unfinished tool work.
- `RunSummary::stop_reason: Option<StopReason>`: Records the terminal observed cause.
- `Event::PromptEnd`: Includes `reason: StopReason` alongside execution flags.
- `Error::RunBudget(BudgetResource)`: Explicitly typed budget exhaustion error.
- `Error::Cancelled`: Explicit user or host cancellation preserved through all adapters.

Tool failure classifications:

- `ToolFailureCategory`: `InvalidRequest`, `Denied`, `Prerequisite`, `Timeout`,
  `OutputLimit`, `Cancelled`, `ProcessExit`, `Unobserved`, `Stalled`.
- `EffectCertainty`: `NotExecuted`, `MayHaveEffects`.
- `RecoveryAction`: `ReviseRequest`, `InspectState`, `FixPrerequisite`, `ReduceOutput`,
  `ReviewLimits`, `StopAndReconcile`.
- `ToolFailure`: Encapsulates `category`, `effects`, bounded printable `message`,
  `recovery`, and `next_step`.
- `Error::ToolPrerequisite { tool, reason }`: Reports approved local resources
  unavailable before dispatch.

### Progress-Aware Tool Protection

`sav::loop_detection` exports:

- `ToolLoopTracker`: Tracks action and observation history.
- `ToolLoopReport`: Contains `kind`, `period`, and `copies`.
- `ToolLoopKind`: Classifies repeated proposals, observations, or action cycles.
- `ProgressEvidence`: Distinguishes `None` from host-validated `StateChanged`.
- `propose(intent, repeatable)`: Checks effect recurrence before dispatch.
- `observe(intent, outcome, repeatable, progress)`: Records completed/refused proposals
  and detects stagnation or cycles across up to 128 fingerprints and 32-action cycles.
- `is_new_observation(intent, outcome)`: Identifies unseen successful observations.

Host-validated state changes clear recurrence history; successful no-op commands do not.
Two autonomous corrections are permitted per prompt. Duplicate proposals in a single
assistant batch consume at most one correction opportunity; remaining proposals receive
paired not-executed results.

### Generation Resilience API

`sav::loop_detection` exports:

- `StreamLoopDetector`: Incremental and terminal repetition detector.
- `RepetitionReport`: Reports channel, unit, period, copy count, and token identity percentage.
- `RepetitionChannel`: `Answer` or `Reasoning` (serialized as snake_case).
- `RepetitionUnit`: `Words` or `Characters` (serialized as snake_case).
- `RecoveryBudget`: Manages prompt-level correction allowances (at most 2 numbered steps).
- `RecoveryStep`: Identifies attempt number and limit.
- `observe(&ModelStreamEvent)` and `finish(&ModelTurn)`: Incremental stream inspection
  and terminal turn verification.
- `observe_while(event, predicate)` and `finish_while(turn, predicate)`: Control-responsive
  variants polling cancellation and steering predicates every 256 Unicode scalars.

Detection operates on an 8-word cadence plus terminal flush. Substantial periods (50+ words)
require 3 copies; shorter periods require at least 6 copies and 48 words total. Near matches
require 94% token identity and sufficient diversity. Unbroken character loops require at
least 1024 scalars and strong periodicity. Tool arguments are not inspected by this detector.

### Runtime Engine and Session Control

`sav::runtime` exports:

- `AgentSession`: Coordinates conversation history, context fitting, and model turns.
- `ModelIdentity { id, model }`: Identifies active provider and model.
- `ContextManager`: Manages token occupancy and compaction across requests.
- `RetryPolicy`: Configures backoff and attempt bounds.
- `NativeRuntime`: Main execution engine driving the bounded agent loop.
- `RunLimits`: Bounded per-task limits (`wall_time: Option<Duration>`,
  `max_tokens: Option<u64>`).
- `RunSummary`: Execution metrics, token counts, and terminal stop reason.
- `ToolOutcome`: Execution result, effect classification, and progress evidence.
- `Event`: Strongly-typed serialized execution events.
- Host traits: `ToolExecutor`, `EventSink`, and `Recorder`.

`NativeRuntime::run_controlled` accepts a cloneable `ControlMailbox` capability:

- `steer`: Submits guidance to an active run.
- `submit`: Atomically classifies idle submissions as tasks and running submissions as guidance.
- Pending mailbox holds at most 32 messages and 1 MiB text. Tasks fit 1 MiB; guidance fits 64 KiB.
- `edit` and `withdraw` succeed only before guidance is claimed by the engine.
- Delivered guidance renews unattended turn and generation attempt allowances while
  preserving cumulative task wall/token accounting.

## Diagnostic Journals and Private Local Controls

### Diagnostic Journals

`sav::observation` provides:

- `RunJournal`: Append-only, newline-delimited JSON writer.
- `JournalFollower`: Non-following file descriptor follower reading ordered records.
- `JournalRecord`: Structured record with `schema_version: 1`, stable `run_id`,
  contiguous 1-based `sequence`, and JSON object `event`.

Records fit within 64 KiB. Files rotate automatically at 64 MiB segments:

- Primary file: `<path>`
- Rotated segments: `<path>.part-NNNNNN`
- Segments are linked via a reserved `journal_segment` event.
- Followers traverse segments strictly by consecutive index, rejecting missing or
  invalid segments and reporting incomplete runs until `run_end`.

### Private Local Control Socket

`ControlServer` listens on an ephemeral Unix domain socket within a fresh private
temporary directory (mode `0700`):

- Socket messages are newline-delimited JSON-RPC requests (`cancel` or `guide` with
  text up to 16 KiB).
- Requests and replies fit within 20 KiB.
- Acknowledgements return `queued`, `cancellation_requested`, or `rejected`.
- The socket is an explicit capability separate from journal paths; client loss does
  not terminate active runs.

## ACP v1 Session Backend API

`sav::acp` implements the Agent Client Protocol v1 driver:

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

### Wire and Framing Rules

- Protocol: ACP version 1 over JSON-RPC 2.0 using newline-delimited framing.
- Frames fit within 64 KiB; traffic bounded to 4096 frames and 4 MiB total per connection.
- `initialize` v1 specifies no client filesystem, terminal, or authentication capabilities.
- `session/new` specifies cwd and empty `mcpServers: []`.
- Reverse requests from the agent are denied on the wire:
  - `session/request_permission`: Denied with `reject_once` option (or `-32602` if absent).
    If cancelling, replies with `cancelled`.
  - Unsupported reverse methods return `-32601` (`Method not found`).
- On host cancellation during a prompt, `sav` sends one `session/cancel` notification.

## Direct Model Transport

`DirectModelTransport` connects exclusively to numeric loopback HTTP endpoints (`127.0.0.1`, `::1`):

- `llama-server`: Default port 9931. Discovers loaded models via `/props` and `/models`.
- `Ollama`: Default port 11434. Discovers loaded models via `/api/ps` and tags via `/api/tags`.
- Serving context window discovery is read without inference from runtime metadata.
- Request payloads fit within 8 MiB; response headers and chunk streams are bounded.
- Deadlines default to 7200 seconds and accept 1..=86400 seconds.
- Streaming applies a 15-second header watchdog (`slot_allocation_timeout`), disabled for
  metadata and unary generation.
- Cadence watchdog monitors decoded generation progress (nonempty answer/reasoning text
  or tool argument tokens). Framing, comments, and empty deltas do not reset cadence.
- Structured output accepts a bounded subset of JSON Schema 2020-12 (max 256 KiB,
  32 levels, 4096 nodes). Schema requests and tool calls cannot be combined in the same turn.

## Standalone CLI Grammar

```
sav setup [--registry PATH] [--force]
sav registry [--registry PATH] [--profile NAME]
sav models --provider PROVIDER [--endpoint URL] [--executable PATH] [--allow-host-discovery] [--json]
sav run --allow-host-execution (--command CMD | --profile NAME) [--context PATH] [--reasoning-effort EFFORT] [--json] [PROMPT]
sav model (--provider PROVIDER --model MODEL | --profile NAME) [--endpoint URL] [--stream] [--show-reasoning] [--output-schema SCHEMA] [--reasoning-effort EFFORT] [--json] [PROMPT]
```

- `run`: Requires `--allow-host-execution`. Rejects file-based prompts (`--file PATH`);
  accepts stdin via `--file -`. Context paths expand as arguments, not sandbox mounts.
- `model`: Strictly text-only inference; executes no tools and spawns no child processes.
- `models`: Non-inferential model listing. Text mode emits IDs line-by-line; JSON mode
  emits format version 1 object with provider, current model ID, and model list.
