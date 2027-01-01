# Kvist Logging and Observability Guide

## Intent and Overview

Kvist is a headless, architecture-driven tool where clarity, determinism, and inspectability are fundamental invariants. Logging in Kvist serves two critical audiences:

1. **Human Operators and Developers**: Need immediate, level-appropriate visibility into command execution, state transitions, sandbox isolation events, model provider requests, and test verification.
2. **Diagnostic Troubleshooting**: Allows pinpointing root causes during failures or test runs without polluting machine-readable stdout channels (such as `--json` outputs or CLI pipelines).

## Core Principles

- **Stream Isolation**: Standard output (`stdout`) is reserved strictly for command outputs (human-readable reports or deterministic JSON objects). All diagnostic and event logging (`tracing`) is emitted exclusively to standard error (`stderr`).
- **Presentation**: Kvist renders human diagnostics and captured stderr as Blad logs, not Markdown. Redirected diagnostics are unstyled; explicitly machine-readable error responses stay native.
- **Level Appropriateness**: Higher log levels (e.g. `INFO`) answer _what_ is happening at key lifecycle milestones. Lower log levels (`DEBUG`, `TRACE`) answer _why_ decisions were made, with full parameter and configuration context.
- **Anti-Spamming & Deduplication**: Loops, polling intervals, stream chunk decoders, and recursive directory walks must never produce repetitive log entries at `INFO` or `WARN`. Aggregate summaries and thresholded logs are used instead.
- **Security & Privacy Boundary**: Secret tokens, API keys, private credentials, and sensitive prompt/response sentinels must never be emitted to global tracing subscribers.
- **Idempotent and Configurable**: Log initialization is safe across multithreaded test suites and configurable dynamically via standard environment variables.

---

## Log Level Disciplines

| Level                         | Purpose                                                                | When to Use                                                                                                                                                            | Information Included                                                                                               |
| :---------------------------- | :--------------------------------------------------------------------- | :--------------------------------------------------------------------------------------------------------------------------------------------------------------------- | :----------------------------------------------------------------------------------------------------------------- |
| **ERROR** (`tracing::error!`) | Hard failures, invariant violations, and aborted workflows.            | Command execution failures, sandbox breach rejections, invalid states, verification errors, unrecoverable provider errors.                                             | Failed operation, target resource (component path, task ID), specific error reason, actionable remediation advice. |
| **WARN** (`tracing::warn!`)   | Recoverable anomalies, retries, fallbacks, or non-fatal discrepancies. | Process supervision restarts (e.g. timeout or loop detection restart), degraded fallback paths, recoverable validation warnings.                                       | Reason for retry/fallback, attempt count vs. max attempts (`attempt N of M`), target resource, recovery action.    |
| **INFO** (`tracing::info!`)   | High-level milestones and workflow lifecycle events.                   | Starting/completing project initialization, discovering components (summary count), launching task in sandbox, test verification outcome, committing accepted changes. | High-level action name, primary resource identifier (task ID, component path), summary counts.                     |
| **DEBUG** (`tracing::debug!`) | Contextual diagnostics explaining decisions and parameters.            | Resolved command arguments, sandbox mount lists, sandbox runner digests, VCS commit OIDs, HTTP status codes, profile resolution.                                       | Parameter values, intermediate hashes/digests, timing durations, exit codes, resolved file paths.                  |
| **TRACE** (`tracing::trace!`) | Fine-grained internal mechanics for deep troubleshooting.              | Step-by-step state machine ticks, single file hash computations, stream chunk sizes, directory walk visits.                                                            | Byte counts, individual file paths, regex matching details (excluding sensitive payload contents).                 |

---

## Environment Variables and Configuration

Kvist respects the following environment variables for filtering log output:

1. `KVIST_LOG`: Kvist-specific log filter (highest priority).
2. `RUST_LOG`: Standard Rust ecosystem filter (fallback if `KVIST_LOG` is unset).

If neither is set, Kvist defaults to `warn` to keep CLI execution quiet and clean during normal operation.

### Usage Examples

- **View high-level workflow events:**

  ```bash
  KVIST_LOG=info kvist task run my_task
  ```

- **Diagnose sandbox and runner execution details:**

  ```bash
  KVIST_LOG=debug kvist task run my_task
  ```

- **Scope debugging to specific modules:**

  ```bash
  KVIST_LOG=kvist::sandbox=debug,kvist::agent=trace kvist task run my_task
  ```

- **Debug tests with logging enabled:**
  ```bash
  KVIST_LOG=debug cargo test -- --nocapture
  ```

---

## Skott Rust sandbox diagnostics

Skott uses `SKOTT_LOG`, falling back to `RUST_LOG`, with the same quiet warning
default. While the interactive composer is open, application diagnostics from
stderr appear as Blad log output in the on-screen transcript, not in the prompt
editor. This does not add them to the agent conversation or the saved session
journal. If diagnostics arrive faster than the UI can display them, the
transcript reports how many were omitted. Diagnostics outside the interactive
session, including headless commands and startup errors, still go to stderr.

For the prepared Rust workspace path:

```bash
SKOTT_LOG=skott::toolchain::rust_environment=debug,skott::sandbox=trace skott ...
```

Debug marks host selection queries, concrete channel resolution, bounded vendor
enumeration/copy, resource preparation/validation, request validation, dispatch
and runner completion. Fields include elapsed milliseconds, identities/counts,
execution/output bounds, exit status and timeout/cancellation/output-limit flags.
Trace adds grant source/destination/access/purpose/identity and environment
**names**, not values. These chain events do not include command text, credentials
or captured output. Paths are diagnostic metadata, not a secret-free evidence
claim; private transcripts have separate privacy rules.

Native diagnostic tests exercise both success and nonzero exit through the real
runner and assert that a command/output sentinel is absent from tracing.
See [sandbox toolchains](sandbox-toolchains-and-vendoring.md) for native commands.

## Anti-Spamming Guidelines

To prevent overwhelming logs and retain high signal-to-noise ratio:

1. **Discovery Scans**:
   - `INFO`: Emit a single summary after completing discovery (e.g. `completed component discovery components_found=4 directories_scanned=28`).
   - `DEBUG`: Log each discovered component candidate.
   - `TRACE`: Log individual directories traversed.
2. **Supervision Retries**:
   - `WARN`: Log exactly once per retry attempt with clear context: `supervisor retrying after timeout (attempt 2/4)`.
   - Polling loops between ticks must not emit logs unless a state transition or threshold event occurs.
3. **Stream Decoding**:
   - Do not log each individual byte or chunk at `INFO` or `DEBUG`.
   - Stream start and finish are logged at `DEBUG`; chunk metrics belong at `TRACE`.

---

## Runtime Session Metadata, Transcripts, and Log Routing

Kvist separates volatile runtime state, persistent execution transcripts, and
diagnostic logs into clean, non-interfering storage domains:

### Scope-Aware Routing: Project vs. Standalone

The [runtime consolidation proposal](proposals/runtime-state-and-session-consolidation.md)
defines the target routing. Krona keeps tab layout in memory and stores
bounded conversation blocks and handoff dispositions in a separate private
journal. It does not save drafts, terminal answers, or executable state.
Bookmarks store a locator, not chat or an approval.

In the shared workspace, Bark presents native command results and progress.
Agent events and prompt diagnostics go to Skott, not the Bark transcript or
the navigator's continuation. Skott's native records retain their existing
formats. `session:ID` selects scoped Skott history from the default project or
private XDG store; `session:protected:` references a protected Kvist run
journal. Neither selector attaches to a worker or makes a recorded run live.

| Artifact Kind           | Managed Project Scope (`<project_root>/.kvist/`) | Standalone User Scope (XDG Base Directories)                                                        | Retention & Rotation Policy                                                    |
| :---------------------- | :----------------------------------------------- | :-------------------------------------------------------------------------------------------------- | :----------------------------------------------------------------------------- |
| **Diagnostic Logs**     | `.kvist/logs/<tool>.log`                         | `$XDG_STATE_HOME/kvist/logs/standalone.log`<br>(default `~/.local/state/kvist/logs/`)               | Rotating: 5 MiB max per file, 3 rotated backups retained (`.log.1`, `.log.2`). |
| **Session Metadata**    | `.kvist/sessions/session.json`                   | `$XDG_STATE_HOME/kvist/sessions/standalone_session.json`                                            | Ephemeral: removed on clean exit; stale sessions (dead PIDs) pruned on launch. |
| **Krona bookmark**      | User-private, outside the checkout                | `$XDG_STATE_HOME/kvist/krona/<digest>.json`                                                          | One bounded document/run locator for a managed checkout; no unmanaged bookmark. |
| **Krona handoffs**      | `.kvist/sessions/krona/<scope-digest>/`           | `$XDG_DATA_HOME/kvist/sessions/krona/<scope-digest>/`                                                | Versioned owner-fenced records and bounded conversation; no execution on reopen. |
| **Transcripts**         | `.kvist/transcripts/segment-NNN.md`              | `$XDG_DATA_HOME/kvist/transcripts/<session_id>.md`<br>(default `~/.local/share/kvist/transcripts/`) | Bounded: segmented at 1 MiB boundaries, latest 100 segments retained.          |
| **Command History**     | `.kvist/history/history.json`                    | `$XDG_DATA_HOME/kvist/history.json`                                                                 | Bounded: 500 most recent unique commands per scope.                            |
| **Caches & Toolchains** | `.kvist/cache/` (or toolchain store)             | `$XDG_CACHE_HOME/kvist/`<br>(default `~/.cache/kvist/`)                                             | Prunable: toolchain tarballs, syntect syntax caches.                           |

### Lifecycle and Security Invariants

1. **Zero Directory Pollution in Standalone Mode:**
   Standalone invocations (`blad /tmp/test.rs`, `skott --cwd /tmp/scratch`)
   **never create a `.kvist/` directory** in the working directory. All runtime
   metadata routes strictly to `$XDG_STATE_HOME` and `$XDG_DATA_HOME`.
2. **Credential Sanitization:**
   All log file appenders, transcript writers, and session state serializes pass
   through the sensitive sentinel sanitizer. Bearer tokens, private keys, API keys,
   and secret environment values are never written to disk.
3. **Atomic Writes:**
   All session metadata, bookmarks, and command history files use atomic write
   replacement (write to sibling temporary file, flush/fsync, atomic rename) to
   prevent corruption during power loss or abrupt termination.
4. **Lock Coordination:**
   An observer record is diagnostic only. The operation owner determines
   lock and recovery state; do not break a lock or replay work based solely
   on a PID found in metadata.
