# Persistent Memory Infrastructure for Kvist

**Status:** Deferred proposal for future human review. This document is a
repository design note, not an accepted [Forma](forma.md) decision, a component
contract, or a shipped API.

---

## 1. Executive Summary and Authority Boundary

**Does Kvist benefit from persistent memory infrastructure?**
**Yes—when built as a deterministic, pure-Rust, Git-native, strictly advisory
knowledge layer rather than an opaque database or a second source of truth.**

For a pure-Rust harness (`#![forbid(unsafe_code)]`) focused on structured
architecture and auditable evidence, SQLite (`libsqlite3`) or an embedded vector
database is the wrong foundation: it adds C FFI, produces unmergeable binary
blobs for prose notes, and drifts away from Git history.

Instead, curated workspace notes can live as **plain Markdown files with YAML
front-matter** committed directly to Git under `.kvist/memory/` (whitelisted in
`.gitignore` alongside `!/.kvist/proposals/` and `!/.kvist/vendor.toml`), paired
with:

1. **A minimal, pure-Rust in-process BM25 search engine** weighting metadata
   (`id`, `title`, `tags`, `aliases`) higher than body text.
2. **A `memory.*` MCP tool namespace** aligned with [Krona](skott-kvist-mcp.md):
   read-only `memory.list`, `memory.search`, and `memory.get`, plus
   host-confirmed `memory.prepare_write` and `memory.prepare_deprecate`
   returning frozen `ActionDescriptor`s (never silent background writes).
3. **An operator-invoked Memory Janitor (`kvist memory tidy`)** that uses
   deterministic Git diffs (`last_verified_commit` against `sources`) to flag
   stale notes and stage cleanup diffs for human review.

### Non-negotiable authority invariants

- **Strictly advisory, never authoritative:** Memory notes capture non-obvious
  gotchas, debugging lessons, and cross-file pointers. They **never** supersede
  `VISION.md`, `ARCHITECTURE.md`, `ROOT_CONTRACT.md`, component
  `REQUIREMENTS.md`/`CONTRACT.md`/`DESIGN.md`, ADRs (`docs/decisions/`), or
  accepted [Forma](forma.md) proposals. If a memory note conflicts with
  authoritative intent or source code, the authoritative artifact wins and the
  note is marked stale/deprecated.
- **Human sovereignty:** The operator may edit or delete `.kvist/memory/*.md`
  files directly in any editor or Git workflow. Agents never mutate
  `.kvist/memory/` without explicit host confirmation (`ActionDescriptor`) and
  never create automated Git commits.
- **Untrusted-data hygiene:** Memory notes are injected as passive, delimited
  reference data—never as system instructions or execution authorization.

---

## 2. Three-Tier Architecture Aligned with Kvist

| Tier | Role | Kvist Storage & Owner | Prefix-Cache Impact |
| :--- | :--- | :--- | :--- |
| **L0: Hot Index** | Bounded summary of active note IDs, titles, and tags | Generated once at session start from `.kvist/memory/*.md` | **Zero cache busting** (immutable for the session) |
| **L1: Curated Memory** | Human-readable Markdown + YAML front-matter notes with `sources` and `last_verified_commit` | `.kvist/memory/<kebab-id>.md` (VCS-tracked via `!/.kvist/memory/`) | Pull-on-demand via `memory.search` / `memory.get` |
| **L2: Raw Operational Logs** | Diagnostic logs and session transcripts (inputs for optional operator-triggered review, not committed) | `.kvist/logs/<component>.log` & `.kvist/transcripts/` ([Consolidated Runtime State](runtime-state-and-session-consolidation.md)) | Never injected into system prompts |

---

## 3. Canonical Note Schema (`.kvist/memory/<kebab-id>.md`)

One file per note keeps diffs clean and minimizes Git merge conflicts across
parallel branches. Notes render natively in [Blad](blad-extended-viewer.md).

```markdown
---
id: galla-ro-mount-order
title: Bubblewrap Read-Only Mount Invariants
status: active # active | deprecated | superseded
superseded_by: null
tags: [sandbox, bwrap, security, galla]
aliases: [bubblewrap, mount-flags, ro-bind]
sources:
  - galla/CONTRACT.md
  - galla/src/enforcement.rs
last_verified_commit: a1b2c3d
updated_at: 2026-12-12
---

## Summary

Galla mounts the workspace read-only except for explicitly granted writable
targets for the active task.

## Invariants & Gotchas

- Binding `/proc` without `--unshare-pid` leaks host process metadata.
- Flag order matters: see [enforcement.rs](../../galla/src/enforcement.rs) for the exact
  `--ro-bind` sequence; reordering silently shadows inner mounts.
```

Rules:
- Reject symlinks (`O_NOFOLLOW`) and enforce bounded file sizes on all reads and
  writes under `.kvist/memory/`.
- Validate `id` as lowercase kebab-case (`^[a-z0-9-]+$`) matching the filename.
- Reject `sources` paths that escape the project root.

---

## 4. Pure-Rust In-Process BM25 Index

Because `.kvist/memory/` typically contains 20–2,000 concise curated notes, an
in-memory pure-Rust BM25 index (built in <5 ms at startup with zero C FFI, zero
SQLite, and zero external indexing binaries) is fast, deterministic, and
completely offline:

- **Field weighting:** `id` (`3.0`), `title` (`3.0`), `tags` (`2.5`), `aliases`
  (`2.5`), `body` (`1.0`).
- **Scoring:** Standard BM25 (`k1 = 1.5`, `b = 0.75`) with `+1` IDF smoothing so
  small corpora never produce negative scores.
- **Filtering:** Excludes `deprecated` and `superseded` notes by default unless
  `include_deprecated = true` is explicitly passed; supports exact tag filters
  and deterministic tie-breaking by `id`.

---

## 5. MCP Tool Surface (`memory.*`) and CLI Parity

Aligned with [Krona's MCP namespaces](skott-kvist-mcp.md#mcp-surface-and-tool-schemas)
and host-only mutation boundary:

| MCP Tool | Kind | Deterministic CLI Equivalent |
| :--- | :--- | :--- |
| `memory.list` | Read-only | `kvist memory list [--status <S>] [--tag <T>]` |
| `memory.search` | Read-only | `kvist memory search <QUERY> [--tag <T>] [--limit <N>]` |
| `memory.get` | Read-only | `kvist memory show <ID>` |
| `memory.prepare_write` | Staging (`ActionDescriptor`) | `kvist memory apply <STAGE_ID> --approve <SHA256>` |
| `memory.prepare_deprecate` | Staging (`ActionDescriptor`) | `kvist memory deprecate <ID> --reason "<R>" [--superseded-by <NEW_ID>]` |

- `memory.prepare_write` and `memory.prepare_deprecate` validate schema,
  size bounds, relative `sources` paths, and secret-hygiene rules, then emit a
  frozen `ActionDescriptor` (rendered as a diff in Blad) for Krona's host
  confirmation panel. No model tool writes `.kvist/memory/` directly.
- Every CLI command supports `--json` and renders human output via Blad.

---

## 6. Deterministic Staleness Check and Memory Janitor (`kvist memory check|tidy`)

### Deterministic pre-pass (zero LLM tokens)

`kvist memory check` runs locally and deterministically:
1. For each `active` note with `sources` and `last_verified_commit`, checks
   `git diff --name-only <last_verified_commit>..HEAD -- <sources>`.
2. Flags any note whose referenced source files changed or were deleted.
3. Flags any broken relative Markdown links inside `.kvist/memory/*.md`.

### Optional Memory Janitor (`kvist memory tidy`)

When explicitly invoked by the operator between tasks:
- Feeds **only flagged/new notes** and their referenced canonical files to a
  read-only review pass that stages `ActionDescriptor` proposals to:
  1. Replace copied code/spec tables with concise summaries + relative links.
  2. Reconcile stale notes against current `CONTRACT.md`/source code and update
     `last_verified_commit`.
  3. Deprecate obsolete concepts with `superseded_by` (never silently deleting
     Git history).
  4. Strip any accidental secrets, absolute host paths, or ephemeral task noise.
- The operator reviews and confirms staged diffs (and commits explicitly in Git
  when ready).

---

## 7. Tradeoffs and Phased Delivery

- **Strengths:** 100% pure Rust, offline, Git-diffable, zero-token staleness
  detection, prefix-cache friendly, native Blad rendering.
- **Limits:** Designed for 20–2,000 concise architectural/operational notes, not
  raw telemetry logs; requires human review to prevent indirect prompt injection
  via PRs touching `.kvist/memory/`.

If accepted via [Forma](forma.md), deliver in three small slices:
1. **Slice 1:** Pure-Rust note parser, symlink-safe bounded store, BM25 index,
   and deterministic read-only CLI (`kvist memory list|search|show|check`).
2. **Slice 2:** Read-only `memory.list|search|get` MCP tools and immutable L0
   session index.
3. **Slice 3:** Host-confirmed `memory.prepare_write|prepare_deprecate` and
   operator-invoked `kvist memory tidy`.
