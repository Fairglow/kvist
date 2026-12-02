<!-- kvist-design-version: 1 -->

# Sav Design

## Architecture Overview

`sav` is the provider-neutral execution and local model transport engine within the
Kvist workspace. It is designed around bounded resource consumption, shell-free process
execution, and strict separation between transport mechanics and host authorization.

`sav` powers:

- **Krona (`kvist`)**: The primary multi-tab conversational workspace TUI, embedding
  `sav`'s native agent session loop, real-time token streaming, and diagnostic journal streams.
- **Bark (`kvist shell`)**: The deterministic CLI shell, running non-interactive batch
  evaluations, task scripts, and automated workflows.
- **Sovra**: The decision engine subsystem handling paused tasks, choices, and
  deterministic scheduling when the agent loop requires steering or intervention.
- **Forma**: The proposal lifecycle subsystem managing architectural specifications
  in `.kvist/proposals/`.
- **Blad**: The polyglot terminal viewer rendering markdown, syntect-highlighted code,
  unified diffs, and tool traces without a vertical scrollbar.

Execution is explicitly parameterized across the four core Kvist roles:
`navigator` (front-end guide), `developer`, `architect`, and `security-reviewer`.
Hosts inject role-specific prompt templates, tool descriptors, and budget ceilings.

## Configuration Hierarchy and Registry Realization

`sav` implements Kvist's 5-file XDG configuration hierarchy, ensuring provider
definitions are decoupled from project repositories:

1. **System Providers**: `/etc/kvist/providers.toml` (system-wide provider pool)
2. **User Configuration**: `$XDG_CONFIG_HOME/kvist/config.toml` (global user defaults)
3. **User Providers**: `$XDG_CONFIG_HOME/kvist/providers.toml` (or `$XDG_CONFIG_HOME/sav/registry.toml`)
4. **Project Configuration**: `<project>/kvist.toml` (version-controlled project baseline)
5. **Project Local Override**: `<project>/.kvist/config.toml` (and `.kvist/providers.toml`)

Visual themes reside centrally in `themes/`. Provider resolution precedence is strictly
deterministic:
`Explicit CLI flag > Project Local (.kvist/) > Project Root (kvist.toml) > User XDG > System (/etc/kvist/)`.

Registry loading uses ordered maps and typed backend variants (`native` or `external-agent`).
Resolution is filesystem-only: it hashes exact source bytes, never probes network
endpoints, and replaces entire named profile definitions rather than merging fields.
Atomic writes use temporary files in the same directory, syncing to disk before renaming.

## Scope-Aware Runtime State Routing

All runtime state is routed according to project boundary detection:

- **Project Scope**: When operating within an identified project root, outputs route to:
  - Diagnostic logs: `<project>/.kvist/logs/`
  - Active and archived sessions: `<project>/.kvist/sessions/`
  - Formatted transcripts: `<project>/.kvist/transcripts/`
- **Standalone Scope**: When executing outside any project root, outputs route to XDG
  Base Directories:
  - Logs: `$XDG_STATE_HOME/kvist/logs/` (fallback: `$HOME/.local/state/kvist/logs/` or `sav/logs/`)
  - Sessions: `$XDG_DATA_HOME/kvist/sessions/` (fallback: `$HOME/.local/share/kvist/sessions/` or `sav/sessions/`)
  - Transcripts: `$XDG_DATA_HOME/kvist/transcripts/` (fallback: `$HOME/.local/share/kvist/transcripts/` or `sav/transcripts/`)

## Module Structure

| Module             | Responsibility                                                                                |
| ------------------ | --------------------------------------------------------------------------------------------- |
| `model`            | Canonical messages, turns, tool intent, capability, and error types                           |
| `command`          | Shell-free argument parsing, placeholder interpolation, and command specifications            |
| `prompt`           | Positional, standard-input, interactive terminal, and private editor-buffer acquisition       |
| `profile`          | Strict bounded profile parsing and formatting-preserving atomic persistence                   |
| `setup`            | Provider selection, bounded probes, model/executable collection, and test qualification       |
| `catalog`          | Bounded HTTP, ACP, and fallback provider-model discovery                                      |
| `acp`              | ACP v1 session backend: turn driving, event mapping, bounded framing, lifecycle               |
| `supervisor`       | Process groups, forward-or-capture streams, idle/loop/wall/output limits, retry, cancellation |
| `direct_transport` | Bounded loopback Ollama and llama-server HTTP client adapters                                 |
| `trajectory`       | Bounded recorded event stream for agent execution trajectories                                |
| `gbnf`             | GBNF grammar escaping for provider tool schemas                                               |
| `interrupt`        | Process-level interrupt registry for signal handling and propagation                          |
| `runtime`          | Native agent session, context manager, retry policy, and driver loop                          |
| `loop_detection`   | Stream repetition detector and progress-aware tool loop tracker                               |
| `observation`      | Append-only diagnostic journals (64 MiB rotation) and private local Unix control socket       |
| `offline_rust`     | Offline native Cargo/Clippy wrappers, environment initialization, and source configs          |
| `lib` / `main`     | Public library surface and standalone CLI entry point                                         |

## Native Agent Runtime Subsystem

The native agent runtime resides in `sav::runtime` and is structured into six focused
modules:

- `runtime::session`: Owns conversation history, event serialization, and host trait definitions (`ToolExecutor`, `EventSink`, `Recorder`).
- `runtime::context`: Manages token occupancy, token counting, and atomic context compaction targeting 65% of context window and message limits.
- `runtime::retry`: Implements deterministic exponential backoff with jitter and attempt ceilings.
- `runtime::driver`: Drives the bounded agent loop, polling cancellation and operation timers.
- `runtime::outcome`: Plain data structures for execution summaries, stop reasons, and tool results.
- `runtime::error`: Strongly typed runtime and execution errors.

### Mailbox and Steering

Interactive steering and task control use a mutex-linearized `ControlMailbox`:

- `steer`: Submits guidance to an active run.
- `submit`: Atomically classifies submissions as new tasks when idle, or guidance when running.
- Pending mailbox bounds: at most 32 messages and 1 MiB total text. Tasks fit 1 MiB; guidance fits 64 KiB.
- Each submission receives a monotonic `GuidanceId`. Edits and withdrawals are permitted
  only before the engine claims the guidance notice.
- Delivered guidance is appended to model context, renewing unattended turn and generation
  attempt allowances while preserving cumulative task token/wall-time accounting.
- Interrupted model turns are treated as provisional: incomplete text is discarded and
  pending tool calls receive paired not-executed results.

### Conversation Rollover and Long Sessions

When context window limits are exceeded (`ModelContextExceeded`), the runtime supports
fresh-conversation rollover:

- A new conversation is initialized retaining the original task prompt, active role
  context, and latest human guidance.
- Completed tool call history is not replayed, preventing duplicate side effects.
- Progress reporting tracks successful compactions across the lifetime of the session.
- Turn, wall-clock, and cumulative-token limits are uncapped by default (`Option::None`),
  allowing extended multi-turn investigations.

## Loop Resilience and Repetition Detection

### Stream Loop Detection (`StreamLoopDetector`)

Stream detection operates incrementally across answer and reasoning channels:

- Retains up to 2048 normalized word fingerprints per channel and up to 8 prefix characters per word.
- Checks periods up to 512 words. Substantial periods (50+ words) require 3 copies;
  shorter periods require at least 6 copies and 48 total words.
- Near matching requires 94% token identity and sufficient token diversity, applied only
  to prose (excluding code blocks, tables, lists, and numeric sequences).
- Bounded markdown state tracking: delimiter checks prevent internal shorter fences from
  closing longer code blocks.
- Unbroken character loops: inspects up to 2048 Unicode scalars, triggering on unbroken
  sequences of at least 1024 scalars with strong periodicity.
- Control predicate polling occurs every 256 Unicode scalars, allowing responsive cancellation.
- Detection triggers bounded autonomous correction via `RecoveryBudget` (allowing at most
  2 corrections per prompt).

### Progress-Aware Tool Protection (`ToolLoopTracker`)

The tool loop tracker maintains action and outcome fingerprints across up to 128 proposals
and cycles up to 32 actions:

- Identifies identical repeated proposals, repeated observation failures, and recurring action cycles.
- Distinguishes legitimate rereads and advancing pagination from stagnant repetition.
- Only host-validated state changes (`ProgressEvidence::StateChanged`) clear recurrence
  history; successful no-op commands do not.
- Stagnation triggers one autonomous correction per batch, pairing all skipped proposals
  with not-executed notices.

## Diagnostic Journals and Private Local Controls

### Diagnostic Journals (`RunJournal` / `JournalFollower`)

Live execution traces are written to append-only newline-delimited JSON files:

- Each record has `schema_version: 1`, stable `run_id`, 1-based `sequence`, and JSON `event`.
- Records fit within 64 KiB.
- Automatic rotation occurs at 64 MiB segment boundaries.
- Rotated segments append `.part-NNNNNN` to the base path, linked by a reserved
  `journal_segment` record.
- `JournalFollower` traverses ordered segments without following symlinks, buffering
  at most one incomplete trailing line.

### Private Local Control Socket (`ControlServer`)

Local IPC control uses an ephemeral Unix domain socket created in a fresh private
temporary directory (mode `0700`):

- Accepts newline-delimited JSON-RPC requests (`cancel` or `guide` with text up to 16 KiB).
- Overall request/reply frame bound is 20 KiB.
- The control server runs on a dedicated joinable thread, validating inputs before
  enqueuing controls into the mailbox.
- Socket closure or client disconnection never terminates the running agent session.

## Sandboxed External-Agent Session Backend (ACP v1)

`sav::acp` implements the Agent Client Protocol v1 backend, driving external coding agents
(e.g., Copilot CLI) inside host-enforced sandboxes:

- Negotiates `initialize` v1 with no client filesystem, terminal, or auth capabilities.
- Opens sessions via `session/new` with the sandbox working directory and empty `mcpServers: []`.
- Enforces strict newline-delimited JSON-RPC framing (max 64 KiB per frame, max 4096 frames
  and 4 MiB total traffic per connection).
- Rejects agent reverse requests during prompt turns:
  - `session/request_permission`: Returns a `reject_once` denial (or `cancelled` if tearing down).
  - Other methods: Returns `-32601` (`Method not found`).
- Maps protocol notifications into canonical journal events (`acp_output`, `acp_reasoning`,
  `acp_plan`, `acp_tool_call`, `acp_tool_call_update`, `acp_context`, `acp_usage`, `acp_stop`).
- On host cancellation during a prompt, sends an unindexed `session/cancel` notification
  before delegating process-group cleanup to the host.

## Direct Model Transport Subsystem

`DirectModelTransport` connects exclusively to loopback HTTP endpoints (`127.0.0.1`, `::1`):

- **Ollama**: Default port 11434. Discovers active loaded models via `/api/ps` and
  available tags via `/api/tags`.
- **llama-server**: Default port 9931. Inspects `/props` for standalone identity and
  router role; router mode queries `/models` selecting entries with `status.value = "loaded"`.
- Context window capacity is discovered directly from provider serving fields
  (`meta.n_ctx` or `default_generation_settings.n_ctx`), ignoring training limits.
- Payloads are bounded to 8 MiB for requests; responses and SSE chunks are bounded.
- Watchdogs:
  - Header watchdog (`slot_allocation_timeout`, default 15s) bounds initial HTTP headers
    during streaming inference.
  - Cadence watchdog monitors decoded generation progress, resetting only on nonempty text,
    reasoning, or tool argument fragments. Framing, comments, and empty deltas do not reset cadence.
- Structured output: Validates JSON schemas against Kvist's common provider subset of
  JSON Schema 2020-12 (max 256 KiB, 32 levels, 4096 nodes). Schema constraints and tool
  definitions cannot be combined in the same request.

## Offline Rust Toolchain Subsystem (`offline_rust`)

The offline Rust subsystem provides reproducible, isolated Cargo and Clippy execution:

- Initialization via `INITIALIZE` configures private rustup settings and creates private
  writable Cargo administrative directories under `${CARGO_HOME:-/tmp/cargo-home}`.
- Links host-provided read-only data mounts at `/rust/cargo-registry` and `/rust/cargo-git`
  into `registry` and `git`.
- `offline_rust::wrapper`: Enforces `--offline` and `--locked` for protected builds.
- `offline_rust::workspace_wrapper`: Enforces `--offline` while omitting forced `--locked`
  to support flexible workspace dependency resolution.
- Optional caller-staged `/rust/runtime/vendor-config.toml` configures explicit directory
  source replacement when portable vendor exports are provided.
- Build-view directories: `KVIST_CARGO_WORKDIR` selects the active Cargo build directory,
  and `KVIST_COMPONENT_BUILD_DIR` maps source paths back to the component namespace for
  compilers and formatters.

## Process Supervision Subsystem

The process supervisor manages external command execution with strict lifecycle guarantees:

- Spawns child processes in fresh Linux process groups (`setpgid`).
- Shell-free execution: Command arguments are parsed into literal argument vectors without
  shell evaluation. Placeholders (`{prompt}`, `{prompt_json}`, `{context_files}`,
  `{target_directory}`, `{reasoning_effort}`) are interpolated safely.
- Supervision streams bounded stdout/stderr via nonblocking channels.
- Enforces configurable idle timeouts, total wall-clock deadlines, and cumulative output byte ceilings.
- Loop and alternating-line detection identifies runaway repetition in subprocess output.
- Process cleanup terminates and reaps the entire process group (`killpg` with `SIGTERM`,
  followed by `SIGKILL` after grace period expiration) before returning or retrying.
- Retry policy: Only configured idle timeouts and deterministic repetition trigger retries
  (with previous attempt warnings); child exit errors, timeouts, and cancellations are terminal.
