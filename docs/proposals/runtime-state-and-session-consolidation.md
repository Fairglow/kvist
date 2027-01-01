# Consolidated Runtime Session Metadata, Diagnostic Logs, and Transcripts

**Status:** Proposal for human review, establishing a unified storage and
lifecycle architecture for runtime session metadata, diagnostic logs, and
operator transcripts across all Kvist tools.

This is a target layout, not an inventory of current paths. Krona keeps
its tabs in memory. The separate owner-fenced handoff journal and bounded
conversation use `.kvist/sessions/krona/` or standalone
`$XDG_DATA_HOME/kvist/sessions/krona/`. Its explicit bookmark is a private
checkout-keyed selector at `$XDG_STATE_HOME/kvist/krona/<digest>.json`
(with the usual home fallback), even for a managed project. Do not move
this user continuity record into project/task state or restore it as a
worker, approval, or saved model grant.

Launching Krona without a ready model does not create project state.
Embedded Bark reuses native history and transcript storage in a project
and private XDG storage otherwise. Reopening never restores dispatch
authority, including when interpretation remains pending.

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
- kvist.log   - per-session    transcripts/ HOME/kvist/ HOME/kvist/ HOME/kvist/
- sav.log     - locks/        - seg-01.md  - logs/     - history/  - toolchains/
- galla.log                   - history/   - sessions/- transcripts/- syntax/
```

### 1. Managed Project Scope (`<project_root>/.kvist/`)

When running inside an initialized or recognized Kvist project:
- **Diagnostic logs (`.kvist/logs/<component>.log`):** Bounded rolling log files
  for `kvist`, `sav`, `galla`, and `skott`.
- **Session metadata (`.kvist/sessions/`):**
  - Per-session records: layout, focus and read-only observer locators.
    Multiple windows may observe one worktree without competing to own it.
  - `locks/`: Non-blocking kernel lock files (`run.lock`, `component.lock`).
- **Transcripts (`.kvist/transcripts/`):**
  - Structured conversation sessions and Markdown transcript segments (see
    [Markdown Transcripts](skott-markdown-transcripts.md)).
  - Bark history is separate from conversation prompts and operator-only
    input. The Bark handoff does not copy commands, output, or approvals into Krona.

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
  - `sessions/`: Per-session standalone window state, where supported.
  - User-private bookmarks, scoped by tool and target, never global grants.
- **Transcripts and History (`$XDG_DATA_HOME/kvist/`, default `~/.local/share/kvist/`):**
  - `history.json`: Line-oriented standalone command history.
  - `transcripts/<session_id>.md`: Standalone session transcripts.
- **Caches (`$XDG_CACHE_HOME/kvist/`, default `~/.cache/kvist/`):**
  - `syntax_cache/`: Pre-compiled `syntect` syntax indexes.
  - `toolchains/`: Downloaded toolchain binaries and native cache receipts.

## Data Schemas

### 1. Session metadata (one record per owner/session)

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

### 2. Continuity bookmarks

Reuse Krona's bounded, versioned locator: a workflow document or a
retained-run selector. The host re-resolves the selector against the same
checkout. Do not persist cached tool bodies, conversation recaps, PIDs,
pending input, operation payloads, or consent in this record.

## Bounded Retention and Rotation Policies

To guarantee that sessions, logs, and transcripts do not grow unboundedly:

| Category | Boundary Threshold | Retention Limit | Action on Overflow |
| --- | --- | --- | --- |
| **Diagnostic Logs** | 5 MiB per file | 3 generations (`.log`, `.log.1`, `.log.2`) | Rotate and compress oldest; delete `.log.3`. |
| **Transcripts** | 1 MiB per segment | Latest 100 segments (configurable) | Prune oldest segment when segment count exceeds limit. |
| **Command History** | 500 lines per scope | 500 unique lines | Deduplicate and drop oldest lines in FIFO order. |
| **Session Metadata** | Bounded record | One record per session | Atomic replacement by the owner; prune closed diagnostic records under a retention policy. |

## Concurrency, Locking, and Integrity

1. **Non-Blocking Ephemeral Locks:**
   Lock files (`session.lock`, `run.lock`) use `rustix::fs::flock` with `LOCK_EX | LOCK_NB`.
   If a lock is held by a live process, secondary tools observe the conflict without
   blocking or corrupting state.
2. **Crash Recovery & Ownership:**
   An observer PID or timestamp is diagnostic, not authority to adopt a task
   or unlink a kernel-locked file. Use the owner's existing lock and recovery
   protocol, distinguish stale metadata from held locks, and never replay
   a work operation to restore a view.
3. **Atomic Writes:**
   All metadata updates (bookmarks, session state, history) write to a sibling
   temporary file (`.session.json.tmp.<pid>`), perform `fsync`, and atomically rename
   over the target file.
4. **Security & Sanitization:**
   Before persisting any log entry, transcript block, or session attribute, payloads
   pass through the shared credential sanitizer, redacting authorization headers,
   private keys, and model API tokens.
