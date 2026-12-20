# Consolidated Runtime Session Metadata, Diagnostic Logs, and Transcripts

**Status:** Proposal for human review, establishing a unified storage and
lifecycle architecture for runtime session metadata, diagnostic logs, and
operator transcripts across all Kvist tools.

## Motivation and Scope

Across the Kvist toolchain (`kvist`, `skott`, `blad`, `sav`, `galla`, `roetter`),
components generate three categories of operational data:
1. **Diagnostic logs:** `tracing` events emitted to stderr and rolling file appenders
   for troubleshooting.
2. **Session metadata:** Live tab descriptors, active locks, run observer PIDs, and
   continuity bookmarks.
3. **Conversational transcripts and command history:** Human-readable CommonMark
   transcripts and command input history lines.

Without a consolidated architecture:
- Standalone tool invocations outside a project risk littering arbitrary directories
  with rogue `.kvist/` folders.
- Different components use inconsistent rotation limits, log locations, or file formats.
- Sensitive API keys or private tokens might inadvertently leak into persistent logs.

This proposal establishes the Best Known Method (BKM) for consolidating runtime
data across managed project environments and standalone executions.

## Scope-Aware Storage Routing

Kvist strictly segregates project-bound artifacts from standalone user data:

```text
┌────────────────────────────────────────────────────────────────────────┐
│                        RUNTIME STATE ROUTING                           │
└────────────────────────────────────┬───────────────────────────────────┘
                                     │
                     Is launch directory inside a
                     managed Kvist project root?
                                     │
                    ┌────────────────┴────────────────┐
                    │                                 │
                   YES                                NO
                    │                                 │
                    v                                 v
      ┌───────────────────────────┐     ┌───────────────────────────┐
      │   Project Workspace Scope │     │     User Standalone Scope │
      │   (<project_root>/.kvist/)│     │        (XDG Directories)  │
      └─────────────┬─────────────┘     └─────────────┬─────────────┘
                    │                                 │
    ┌───────────────┼───────────────┐ ┌───────────────┼───────────────┐
    │               │               │ │               │               │
    v               v               v v               v               v
.kvist/logs/  .kvist/sessions/ .kvist/ $XDG_STATE_   $XDG_DATA_   $XDG_CACHE_
- kvist.log   - session.json   transcripts/ HOME/kvist/ HOME/kvist/ HOME/kvist/
- sav.log     - bookmarks.json - seg-01.md  - logs/     - history/  - toolchains/
- galla.log   - observer.json  - history.json- sessions/- transcripts/- syntax/
```

### 1. Managed Project Scope (`<project_root>/.kvist/`)

When running inside an initialized or recognized Kvist project:
- **Diagnostic logs (`.kvist/logs/<component>.log`):** Bounded rolling log files
  for `kvist`, `sav`, `galla`, and `skott`.
- **Session metadata (`.kvist/sessions/`):**
  - `session.json`: Active Krona/Skott tab layouts, focused slot, active observer PIDs.
  - `bookmarks.json`: Private project continuity bookmarks across restarts.
  - `locks/`: Non-blocking kernel lock files (`run.lock`, `component.lock`).
- **Transcripts (`.kvist/transcripts/`):**
  - Structured conversation sessions and Markdown transcript segments (see
    [Markdown Transcripts](skott-markdown-transcripts.md)).
  - Command input history (`history.json`) for Bark and Krona composer recall.

**VCS separation under `.kvist/`:** All *runtime* directories under
`<project_root>/.kvist/` (`config.toml`, `logs/`, `sessions/`, `transcripts/`,
caches, scratch, and vendored artifacts) are gitignored so developer-local
session history and logs stay private. Explicitly VCS-tracked project stores
under `.kvist/`—namely `.kvist/vendor.toml`, `.kvist/proposals/`
([Forma](forma.md)), and the proposed `.kvist/ledger/`
([Internal Task Ledger](internal-task-ledger.md)) and `.kvist/memory/`
([Persistent Memory](persistent-memory.md))—are whitelisted individually in
`.gitignore`.

### 2. Standalone User Scope (XDG Base Directories)

When any tool runs standalone on arbitrary paths outside a managed project
(e.g. `blad /var/log/syslog`, `skott --cwd /tmp/scratch`):
- **Zero Pollution Invariant:** Tools **never create `.kvist/`** in random directories.
- **State and Ephemeral Sessions (`$XDG_STATE_HOME/kvist/`, default `~/.local/state/kvist/`):**
  - `logs/standalone.log`: Consolidated rotating log for standalone tool runs.
  - `sessions/standalone_session.json`: Active tabs and temporary window state.
  - `bookmarks.json`: Global standalone bookmarks.
- **Transcripts and History (`$XDG_DATA_HOME/kvist/`, default `~/.local/share/kvist/`):**
  - `history.json`: Line-oriented standalone command history.
  - `transcripts/<session_id>.md`: Standalone session transcripts.
- **Caches (`$XDG_CACHE_HOME/kvist/`, default `~/.cache/kvist/`):**
  - `syntax_cache/`: Pre-compiled `syntect` syntax indexes.
  - `toolchains/`: Downloaded toolchain binaries and native cache receipts.

## Data Schemas

### 1. Session Metadata (`session.json`)

```json
{
  "schema_version": 1,
  "session_id": "ses-8f2a1b9c",
  "pid": 265214,
  "created_at": "2026-12-02T10:00:00Z",
  "updated_at": "2026-12-02T10:15:30Z",
  "active_slot": 1,
  "tabs": [
    {
      "slot": 1,
      "kind": "krona",
      "title": "Kvist Navigator",
      "activity": "idle",
      "pinned": true
    },
    {
      "slot": 2,
      "kind": "blad",
      "title": "sav/CONTRACT.md",
      "target": "sav/CONTRACT.md",
      "scroll_offset": 45,
      "pinned": false
    },
    {
      "slot": 3,
      "kind": "observer",
      "title": "Run #14",
      "target_run_id": "run-7a2e",
      "activity": "running",
      "pinned": false
    }
  ]
}
```

### 2. Continuity Bookmarks (`bookmarks.json`)

```json
{
  "schema_version": 1,
  "project_dir": "/opt/proj/kvist",
  "saved_at": "2026-12-02T10:20:00Z",
  "focus_component": "sav",
  "last_task_id": "upgrade-handshake",
  "last_run_id": "run-7a2e",
  "event_cursor": "evt-1048",
  "redacted_recap": "Operator discussed upgrade negotiation; staged Plan plan-d9c4 for sav."
}
```

## Bounded Retention and Rotation Policies

To guarantee that sessions, logs, and transcripts do not grow unboundedly:

| Category | Boundary Threshold | Retention Limit | Action on Overflow |
| --- | --- | --- | --- |
| **Diagnostic Logs** | 5 MiB per file | 3 generations (`.log`, `.log.1`, `.log.2`) | Rotate and compress oldest; delete `.log.3`. |
| **Transcripts** | 1 MiB per segment | Latest 100 segments (configurable) | Prune oldest segment when segment count exceeds limit. |
| **Command History** | 500 lines per scope | 500 unique lines | Deduplicate and drop oldest lines in FIFO order. |
| **Session Metadata** | Single active session file | 1 live file per workspace | Atomic overwrite; stale sessions pruned if PID is dead. |

## Concurrency, Locking, and Integrity

1. **Non-Blocking Ephemeral Locks:**
   Lock files (`session.lock`, `run.lock`) use `rustix::fs::flock` with `LOCK_EX | LOCK_NB`.
   If a lock is held by a live process, secondary tools observe the conflict without
   blocking or corrupting state.
2. **Crash Recovery & Stale Lock Pruning:**
   Every lock file records the owner's PID and creation timestamp. If a lock file
   exists but the recorded PID does not correspond to a live process (`kill(pid, 0) == ESRCH`),
   the stale lock is cleanly removed and reclaimed on the next launch.
3. **Atomic Writes:**
   All metadata updates (bookmarks, session state, history) write to a sibling
   temporary file (`.session.json.tmp.<pid>`), perform `fsync`, and atomically rename
   over the target file.
4. **Security & Sanitization:**
   Before persisting any log entry, transcript block, or session attribute, payloads
   pass through the shared credential sanitizer, redacting authorization headers,
   private keys, and model API tokens.
